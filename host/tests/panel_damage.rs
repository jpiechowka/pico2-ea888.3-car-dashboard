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
//! Exact pixel reconstruction and bounded damage planning across both display geometries.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;
#[cfg(test)]
mod tests {
    //! Exact pixel reconstruction and bounded damage planning across both display geometries.
    use dashboard_host_validation::display::damage::{DamagePlan, PanelHistory, Region};
    use dashboard_host_validation::display::pipeline::{BufferId, FrameToken};
    use dashboard_host_validation::display::{FrameBuffer, HEIGHT, WIDTH};

    use super::checks::{Checked as _, check, check_eq};

    /// Copies RGB565 pixels from `source` into modeled `panel` using `plan` windows and row strides.
    /// Rejects inconsistent payload lengths or out-of-buffer regions; untouched pixels remain unchanged.
    ///
    /// # Errors
    /// Returns an error for a bad window, source stride, payload length or destination offset.
    fn apply(
        panel: &mut FrameBuffer,
        source: &FrameBuffer,
        plan: &DamagePlan,
    ) -> Result<(), String> {
        // Emulate CASET/RASET/RAMWR, consuming the same stride iterator as the driver.
        for region in plan.regions() {
            let [x0, x1] = region.columns().map(u16::from_be_bytes);
            let [y0, y1] = region.rows().map(u16::from_be_bytes);
            let mut bytes = Vec::new();
            for range in region.payload_ranges() {
                bytes.extend_from_slice(source.get(range).checked()?);
            }
            let columns = usize::from(x1.checked_sub(x0).checked()?) + 1;
            let rows = usize::from(y1.checked_sub(y0).checked()?) + 1;
            check_eq!(
                bytes.len(),
                columns.checked_mul(rows).checked()?.checked_mul(2).checked()?
            );
            let mut pixels = bytes.as_chunks::<2>().0.iter();
            for y in y0..=y1 {
                for x in x0..=x1 {
                    let at = usize::from(y)
                        .checked_mul(usize::from(plan.geometry().width()))
                        .checked()?
                        .checked_add(usize::from(x))
                        .checked()?
                        .checked_mul(2)
                        .checked()?;
                    panel
                        .get_mut(at..at.checked_add(2).checked()?)
                        .checked()?
                        .copy_from_slice(pixels.next().checked()?);
                }
            }
            check!(pixels.next().is_none());
        }
        Ok(())
    }

    /// Invalid extents reject; inclusive panel coordinates preserve row strides at the bottom-right edge.
    ///
    /// # Errors
    /// Returns an error for a rejected valid window, wrong inclusive address or flattened stride.
    #[test]
    fn valid_regions_use_inclusive_panel_addresses_and_never_flatten_strided_rows() -> Result<(), String> {
        for invalid in [
            (0, 0, 0, 1),
            (0, 0, 1, 0),
            (319, 239, 2, 1),
            (320, 0, 1, 1),
            (u16::MAX, 1, u16::MAX, 1),
        ] {
            check!(Region::new(invalid.0, invalid.1, invalid.2, invalid.3).is_none());
        }
        let region = Region::new(319, 237, 1, 3).checked()?;
        check_eq!(region.columns(), [319_u16.to_be_bytes(); 2]);
        check_eq!(region.rows(), [237_u16.to_be_bytes(), 239_u16.to_be_bytes()]);
        check_eq!(
            region.payload_ranges().collect::<Vec<_>>(),
            vec![152_318..152_320, 152_958..152_960, 153_598..153_600]
        );
        check_eq!(Region::full().payload_ranges().collect::<Vec<_>>(), vec![0..153_600]);
        Ok(())
    }

    /// Identical frames produce no bytes; dense changes fall back to one full 153,600-byte transfer.
    ///
    /// # Errors
    /// Returns an error for a redundant transfer or missing full-frame fallback.
    #[test]
    fn stationary_panel_sends_nothing_and_dense_changes_fall_back_to_full() -> Result<(), String> {
        let first = Box::new(FrameBuffer::new());
        let mut second = Box::new(FrameBuffer::new());
        let unchanged = DamagePlan::between(&first, &second);
        check!(unchanged.is_empty());
        check_eq!(unchanged.bytes(), 0);
        second.fill(0x55);
        let plan = DamagePlan::between(&first, &second);
        check!(plan.is_full());
        check_eq!(plan.bytes(), 153_600);
        check_eq!(plan.transfer_count(), 1);
        Ok(())
    }

    /// Sparse vertical stripes exceeding the transfer-start budget collapse to a single full transfer.
    ///
    /// # Errors
    /// Returns an error for a stripe pattern exceeding the window budget.
    #[test]
    fn thin_vertical_stripes_cannot_create_thousands_of_dma_starts() -> Result<(), String> {
        let previous = Box::<FrameBuffer>::default();
        let mut current = Box::<FrameBuffer>::default();
        for y in 0..HEIGHT {
            for x in (0..WIDTH).step_by(32) {
                *current.get_mut((y * WIDTH + x) * 2).checked()? = 0xFF;
            }
        }
        let plan = DamagePlan::between(&previous, &current);
        check!(plan.is_full());
        check_eq!(plan.transfer_count(), 1);
        Ok(())
    }

    /// Corner and interior changes in both RGB565 bytes reconstruct exact panel contents through partial plans.
    ///
    /// # Errors
    /// Returns an error for an incorrect corner pixel or swapped color byte.
    #[test]
    fn every_corner_and_rgb565_byte_produces_exact_panel_content() -> Result<(), String> {
        let mut panel = Box::new(FrameBuffer::new());
        let mut next = Box::new(FrameBuffer::new());
        for (x, y) in [(0, 0), (319, 0), (0, 239), (319, 239), (17, 29), (254, 128)] {
            let at = (y * WIDTH + x) * 2;
            *next.get_mut(at).checked()? = 0xA5;
            *next.get_mut(at + 1).checked()? = 0x5A;
            let plan = DamagePlan::between(&panel, &next);
            check!(plan.bytes() < 153_600);
            apply(&mut panel, &next, &plan)?;
            check!(panel == next);
        }
        Ok(())
    }

    /// Deterministic randomized changes preserve every pixel within sixteen windows and full-frame byte limits.
    ///
    /// # Errors
    /// Returns an error for a lost change or union exceeding the transfer budget.
    #[test]
    fn randomized_damage_union_and_window_budget_never_lose_a_pixel() -> Result<(), String> {
        let mut panel = Box::new(FrameBuffer::new());
        let mut next = Box::new(FrameBuffer::new());
        let mut seed = 0x1928_2350_u32;
        for frame in 0_u16..250 {
            for _ in 0..frame.checked_rem(71).checked()? {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let at = usize::try_from(seed).checked()?.checked_rem(WIDTH * HEIGHT).checked()? * 2;
                *next.get_mut(at).checked()? = seed.to_le_bytes()[2];
                *next.get_mut(at + 1).checked()? = seed.to_le_bytes()[3];
            }
            let plan = DamagePlan::between(&panel, &next);
            check!(plan.regions().len() <= 16);
            check!(plan.bytes() <= 153_600);
            apply(&mut panel, &next, &plan)?;
            check!(panel == next, "frame {frame}");
        }
        Ok(())
    }

    /// Both bytes at every horizontal band's corner select exactly one 16-by-16 tile and reconstruct it.
    ///
    /// # Errors
    /// Returns an error for a damaged byte at a tile-band boundary.
    #[test]
    fn first_and_last_bytes_of_every_tile_band_reconstruct_exact_pixels() -> Result<(), String> {
        let previous = Box::<FrameBuffer>::default();
        let mut next = Box::<FrameBuffer>::default();
        let mut panel = Box::<FrameBuffer>::default();
        for band_y in (0..HEIGHT).step_by(16) {
            for (x, y) in [(0, band_y), (319, band_y), (0, band_y + 15), (319, band_y + 15)] {
                for byte in 0..2 {
                    let at = (y * WIDTH + x) * 2 + byte;
                    *next.get_mut(at).checked()? = 0x80;
                    let plan = DamagePlan::between(&previous, &next);
                    check_eq!(
                        plan.regions(),
                        &[Region::new(
                            u16::try_from(x & !15_usize).checked()?,
                            u16::try_from(band_y).checked()?,
                            16,
                            16
                        )
                        .checked()?]
                    );
                    apply(&mut panel, &next, &plan)?;
                    check!(panel == next, "pixel ({x}, {y}), byte {byte}");
                    *next.get_mut(at).checked()? = 0;
                    *panel.get_mut(at).checked()? = 0;
                }
            }
        }
        Ok(())
    }

    /// A mismatch on the last row still covers the full height of its tile.
    /// Dirty columns on different rows of the same band must all survive.
    ///
    /// # Errors
    /// Return missing rows, leading gaps or incorrect transfer bounds.
    #[test]
    fn clean_prefix_rows_never_shrink_the_tile_or_hide_later_columns() -> Result<(), String> {
        use dashboard_config::Geometry;
        for geometry in Geometry::ALL {
            let stride = usize::from(geometry.width()).strict_mul(2);
            for first in 0_usize..16 {
                let mut panel = Box::<FrameBuffer>::default();
                let mut next = Box::<FrameBuffer>::default();
                *next.get_mut(first.strict_mul(stride)).checked()? = 1;
                *next.get_mut(16_usize.strict_mul(stride).strict_sub(1)).checked()? = 2;
                let plan = DamagePlan::for_completed(geometry, &panel, &next);
                check_eq!(plan.regions().len(), 2);
                check_eq!(plan.bytes(), 1024);
                for region in plan.regions() {
                    check_eq!(region.rows(), [0_u16.to_be_bytes(), 15_u16.to_be_bytes()]);
                }
                apply(&mut panel, &next, &plan)?;
                check!(panel.as_ref() == next.as_ref());
            }
        }
        Ok(())
    }

    /// Two payload bytes per pixel, alternating clean separators, gaps, exact
    /// 128-start and 75% cutoffs. The earliest window extends below the last.
    ///
    /// # Errors
    /// Return an error on an unsafe expansion, missing pixel or wrong stride.
    #[test]
    fn completed_base_expands_only_bounded_over_budget_damage() -> Result<(), String> {
        use dashboard_config::Geometry;
        for geometry in [Geometry::Landscape, Geometry::Portrait] {
            let stride = usize::from(geometry.width()).strict_mul(2);
            for height in [128_usize, 144, 176, 192, 224, 240] {
                let mut panel = Box::<FrameBuffer>::default();
                let mut next = Box::<FrameBuffer>::default();
                for row in next.chunks_exact_mut(stride).step_by(16).take(height.strict_div(16)) {
                    *row.last_mut().checked()? = 1;
                }
                let original = DamagePlan::between_in(geometry, &panel, &next);
                let plan = DamagePlan::for_completed(geometry, &panel, &next);
                check_eq!(original.is_full(), height > 128);
                if height == 128 {
                    check_eq!(plan.regions(), original.regions());
                    check_eq!(plan.transfer_count(), 128);
                } else {
                    check_eq!(plan.transfer_count(), 1);
                    check_eq!(plan.is_full(), stride.strict_mul(height) >= 115_200);
                    check_eq!(
                        plan.bytes(),
                        if plan.is_full() {
                            153_600
                        } else {
                            stride.strict_mul(height)
                        }
                    );
                }
                apply(&mut panel, &next, &plan)?;
                check!(panel.as_ref() == next.as_ref());
            }
            let mut panel = Box::<FrameBuffer>::default();
            let mut next = Box::<FrameBuffer>::default();
            for row in next.chunks_exact_mut(stride).skip(16).step_by(16).take(7) {
                *row.first_mut().checked()? = 1;
            }
            for x in [64, 128] {
                *next.get_mut(stride.strict_mul(32).strict_add(x)).checked()? = 3;
            }
            let plan = DamagePlan::for_completed(geometry, &panel, &next);
            check_eq!(
                plan.regions(),
                &[Region::new_in(geometry, 0, 16, geometry.width(), 112).checked()?]
            );
            apply(&mut panel, &next, &plan)?;
            check!(panel.as_ref() == next.as_ref());
            next.fill(0);
            for row in next.chunks_exact_mut(stride).take(80).step_by(16) {
                for byte in row.iter_mut().step_by(64).take(6) {
                    *byte = 1;
                }
            }
            // Stagger alternating rows to exhaust the region capacity before the last dirty row.
            for row in next.chunks_exact_mut(stride).skip(16).take(64).step_by(32) {
                row.rotate_left(32);
            }
            panel.fill(0);
            check!(DamagePlan::for_completed(geometry, &panel, &next).is_full());
        }
        Ok(())
    }

    /// Returns an unchecked fixture token combining physical `buffer` and monotonic `sequence` identity.
    fn token(
        buffer: BufferId,
        sequence: u64,
    ) -> FrameToken {
        FrameToken { buffer, sequence }
    }

    /// Partial updates require the exact completed, unmodified buffer generation; stale identities reject.
    ///
    /// # Errors
    /// Returns an error for selection of a stale or modified partial base.
    #[test]
    fn partial_base_must_be_the_exact_completed_and_unmodified_generation() -> Result<(), String> {
        let (a1, b2, a3) = (
            token(BufferId::First, 1),
            token(BufferId::Second, 2),
            token(BufferId::First, 3),
        );
        let mut history = PanelHistory::new();
        check_eq!(history.reference(), None);
        history.begin_render(a1).checked()?;
        check!(history.queue(a1, Some(b2)).is_err());
        history.queue(a1, None).checked()?;
        check!(history.complete(b2).is_err());
        check!(history.begin_render(a3).is_err()); // A is still DMA-owned.
        history.complete(a1).checked()?;
        check_eq!(history.reference(), Some(a1));
        check!(history.complete(a1).is_err());
        history.begin_render(b2).checked()?;
        check!(history.queue(b2, Some(a3)).is_err());
        history.queue(b2, Some(a1)).checked()?;
        history.begin_render(a3).checked()?; // B is in flight, A may be rendered.
        check_eq!(history.reference(), None);
        check!(history.complete(a1).is_err());
        history.complete(b2).checked()?;
        check_eq!(history.reference(), Some(b2));
        history.queue(a3, Some(b2)).checked()?;
        history.complete(a3).checked()?;
        check_eq!(history.reference(), Some(a3));
        check!(history.begin_render(a1).is_err());
        Ok(())
    }

    /// Repeated unsubmitted renders on the other buffer retain the last completed panel generation.
    ///
    /// # Errors
    /// Returns an error for an unexpected panel generation change on repeated content.
    #[test]
    fn stationary_render_can_repeat_without_changing_the_panel_generation() -> Result<(), String> {
        let mut history = PanelHistory::new();
        let a1 = token(BufferId::First, 1);
        history.begin_render(a1).checked()?;
        history.queue(a1, None).checked()?;
        history.complete(a1).checked()?;
        for sequence in 2..100 {
            history.begin_render(token(BufferId::Second, sequence)).checked()?;
            check_eq!(history.reference(), Some(a1));
        }
        check!(history.begin_render(token(BufferId::Second, 0)).is_err());
        check_eq!(history.reference(), Some(a1));
        Ok(())
    }

    /// Only Ready storage can be discarded; rendering, queued, in-flight and already-free states reject.
    ///
    /// # Errors
    /// Returns an error for a discard outside the ready state or rejection of a ready frame.
    #[test]
    fn only_ready_frames_can_be_discarded_without_a_transfer() -> Result<(), String> {
        use dashboard_host_validation::display::pipeline::{BufferState, FrameLifecycle};
        let mut lifecycle = FrameLifecycle::new();
        let first = lifecycle.begin(BufferId::First).checked()?;
        check!(lifecycle.discard(first).is_err());
        lifecycle.ready(first).checked()?;
        lifecycle.discard(first).checked()?;
        check_eq!(lifecycle.state(BufferId::First), BufferState::Free);
        check!(lifecycle.discard(first).is_err());
        let next = lifecycle.begin(BufferId::First).checked()?;
        lifecycle.ready(next).checked()?;
        lifecycle.queue(next).checked()?;
        check!(lifecycle.discard(next).is_err());
        lifecycle.started(next).checked()?;
        check!(lifecycle.discard(next).is_err());
        Ok(())
    }

    /// Portrait bottom-row changes use 240-pixel strides and stay inside the fixed framebuffer capacity.
    ///
    /// # Errors
    /// Returns an error for bottom-row loss or incorrect portrait stride.
    #[test]
    fn portrait_damage_covers_bottom_row_and_uses_bounded_stride() -> Result<(), String> {
        use dashboard_config::Geometry;
        let geometry = Geometry::Portrait;
        check!(Region::new_in(geometry, 239, 319, 2, 1).is_none());
        check!(Region::new_in(geometry, 0, 320, 1, 1).is_none());
        let region = Region::new_in(geometry, 239, 317, 1, 3).checked()?;
        check_eq!(
            region.payload_ranges().collect::<Vec<_>>(),
            vec![152_638..152_640, 153_118..153_120, 153_598..153_600]
        );
        let previous = Box::<FrameBuffer>::default();
        let mut current = Box::<FrameBuffer>::default();
        *current.get_mut(153_599).checked()? = 1;
        let plan = DamagePlan::between_in(geometry, &previous, &current);
        check_eq!(plan.geometry(), geometry);
        check_eq!(plan.regions(), &[Region::new_in(geometry, 224, 304, 16, 16).checked()?]);
        check!(
            plan.regions()
                .iter()
                .flat_map(|tile| tile.payload_ranges())
                .all(|range| range.end <= 153_600)
        );
        let full = DamagePlan::full_in(geometry);
        check!(full.is_full());
        check_eq!(full.transfer_count(), 1);
        check_eq!(full.bytes(), 153_600);
        Ok(())
    }

    /// Orientation changes invalidate partial bases even for identical pixels until a full frame completes.
    ///
    /// # Errors
    /// Returns an error for a partial base reused across orientations.
    #[test]
    fn changed_orientation_requires_full_base_even_for_identical_black_pixels() -> Result<(), String> {
        use dashboard_config::Orientation;
        use dashboard_host_validation::display::damage::GenerationError;
        let mut history = PanelHistory::new();
        let first = token(BufferId::First, 1);
        let second = token(BufferId::Second, 2);
        history.begin_render_in(first, Orientation::Landscape).checked()?;
        history.queue(first, None).checked()?;
        history.complete(first).checked()?;
        history.begin_render_in(second, Orientation::Portrait).checked()?;
        check_eq!(history.reference_for(Orientation::Portrait), None);
        check_eq!(history.queue(second, Some(first)), Err(GenerationError::WrongBase));
        history.queue(second, None).checked()?;
        check_eq!(history.panel_orientation(), Some(Orientation::Landscape));
        check!(history.complete(first).is_err());
        history.complete(second).checked()?;
        check_eq!(history.panel_orientation(), Some(Orientation::Portrait));
        check_eq!(history.reference_for(Orientation::Portrait), Some(second));
        check_eq!(history.reference_for(Orientation::PortraitInverted), None);
        Ok(())
    }

    /// Both geometries reconstruct tile boundaries and random unions within sixteen windows and 128 starts.
    ///
    /// # Errors
    /// Returns an error for a tile or union mismatch in either geometry.
    #[test]
    fn both_geometries_reconstruct_every_tile_boundary_and_random_union() -> Result<(), String> {
        use dashboard_config::Geometry;
        for geometry in Geometry::ALL {
            let width = usize::from(geometry.width());
            let height = usize::from(geometry.height());
            let previous = Box::<FrameBuffer>::default();
            let mut next = Box::<FrameBuffer>::default();
            for y in (0..height).step_by(16) {
                for x in (0..width).step_by(16) {
                    for (px, py) in [(x, y), (x + 15, y + 15)] {
                        let at = (py * width + px) * 2;
                        *next.get_mut(at + 1).checked()? = 0x91;
                        let plan = DamagePlan::between_in(geometry, &previous, &next);
                        check_eq!(
                            plan.regions(),
                            &[Region::new_in(
                                geometry,
                                u16::try_from(x).checked()?,
                                u16::try_from(y).checked()?,
                                16,
                                16
                            )
                            .checked()?]
                        );
                        let mut panel = Box::<FrameBuffer>::default();
                        apply(&mut panel, &next, &plan)?;
                        check!(panel == next);
                        *next.get_mut(at + 1).checked()? = 0;
                    }
                }
            }
            let mut panel = Box::<FrameBuffer>::default();
            let mut seed = 0x2350_u32;
            for count in 0_i32..100_i32 {
                for _ in 0_i32..count {
                    seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    *next
                        .get_mut(usize::try_from(seed).checked()?.checked_rem(153_600).checked()?)
                        .checked()? = seed.to_le_bytes()[3];
                }
                let plan = DamagePlan::between_in(geometry, &panel, &next);
                check!(plan.regions().len() <= 16 && plan.transfer_count() <= 128);
                apply(&mut panel, &next, &plan)?;
                check!(panel == next);
            }
            let band = Region::new_in(geometry, 0, geometry.height() - 16, geometry.width(), 16).checked()?;
            check_eq!(
                band.payload_ranges().collect::<Vec<_>>(),
                vec![153_600 - width * 16 * 2..153_600]
            );
        }
        Ok(())
    }

    /// Target orientation follows the queued transfer while completed orientation awaits its acknowledgment.
    ///
    /// # Errors
    /// Returns an error for a render using the old orientation after rotation.
    #[test]
    fn render_transition_follows_pending_orientation_before_old_completion() -> Result<(), String> {
        use dashboard_config::Orientation;
        let mut history = PanelHistory::new();
        let first = token(BufferId::First, 1);
        let second = token(BufferId::Second, 2);
        history.begin_render_in(first, Orientation::Landscape).checked()?;
        history.queue(first, None).checked()?;
        history.complete(first).checked()?;
        history.begin_render_in(second, Orientation::Portrait).checked()?;
        check_eq!(history.target_orientation(), Some(Orientation::Landscape));
        history.queue(second, None).checked()?;
        check_eq!(history.target_orientation(), Some(Orientation::Portrait));
        let next = token(BufferId::First, 3);
        history.begin_render_in(next, Orientation::Landscape).checked()?;
        check_eq!(history.target_orientation(), Some(Orientation::Portrait));
        history.complete(second).checked()?;
        check_eq!(history.target_orientation(), Some(Orientation::Portrait));
        Ok(())
    }

    /// Region storage remains six bytes, preserving the plan-copy size assumption used by image admission.
    ///
    /// # Errors
    /// Returns an error for an oriented region exceeding trace storage.
    #[test]
    fn oriented_regions_fit_the_vehicle_trace_storage_budget() -> Result<(), String> {
        // Plans are copied into the producer/consumer futures and channel slots.
        // Six-byte rectangles meet the 64 KiB core0 headroom requirement with tracing.
        check_eq!(size_of::<Region>(), 6);
        Ok(())
    }

    /// Every origin preserves inclusive endpoints, exact byte counts and geometry-specific strides.
    ///
    /// # Errors
    /// Returns an error for an incorrect stride or inclusive boundary at any region origin.
    #[test]
    fn every_region_origin_preserves_orientation_stride_and_inclusive_addresses() -> Result<(), String> {
        use dashboard_config::Geometry;
        for geometry in [Geometry::Landscape, Geometry::Portrait] {
            for y in 0..geometry.height() {
                for x in 0..geometry.width() {
                    for (width, height) in [(1, 1), (geometry.width() - x, geometry.height() - y)] {
                        let region = Region::new_in(geometry, x, y, width, height).checked()?;
                        check_eq!(region.columns().map(u16::from_be_bytes), [x, x + width - 1]);
                        check_eq!(region.rows().map(u16::from_be_bytes), [y, y + height - 1]);
                        let ranges: Vec<_> = region.payload_ranges().collect();
                        let start = (usize::from(y) * usize::from(geometry.width()) + usize::from(x)) * 2;
                        check_eq!(ranges.first().checked()?.start, start);
                        check_eq!(ranges.iter().map(ExactSizeIterator::len).sum::<usize>(), region.bytes());
                        if width == geometry.width() {
                            check_eq!(ranges, vec![start..start + region.bytes()]);
                        } else {
                            check_eq!(ranges.len(), usize::from(height));
                            for (row, range) in ranges.iter().enumerate() {
                                check_eq!(
                                    *range,
                                    start + row * usize::from(geometry.width()) * 2
                                        ..start + row * usize::from(geometry.width()) * 2 + usize::from(width) * 2
                                );
                            }
                        }
                    }
                }
            }
            for x in [geometry.width(), 0x8000, u16::MAX] {
                check!(Region::new_in(geometry, x, 0, 1, 1).is_none());
            }
        }
        Ok(())
    }

    /// Invalid wide extents reject before narrowing; tall merged stripes retain the full portrait tail.
    ///
    /// # Errors
    /// Returns an error for a narrowed extent or invalid merged height.
    #[test]
    fn merged_native_height_and_rejected_extents_never_narrow_before_validation() -> Result<(), String> {
        use dashboard_config::Geometry;
        for geometry in [Geometry::Landscape, Geometry::Portrait] {
            for (x, y, width, height) in [
                (0, 0, 0, 1),
                (0, 0, 1, 0),
                (0, 0, 256, 256),
                (0, 0, u16::MAX, 1),
                (0, 0, 1, u16::MAX),
                (0, u16::MAX, 1, 1),
            ] {
                check!(Region::new_in(geometry, x, y, width, height).is_none());
            }
            let previous = Box::<FrameBuffer>::default();
            let mut current = Box::<FrameBuffer>::default();
            for y in 0..usize::from(geometry.height()) {
                *current.get_mut(y * usize::from(geometry.width()) * 2).checked()? = 0xAB;
            }
            // A vertically merged narrow stripe exceeds the DMA-start budget.
            // In portrait its height crosses 255; truncation would miss the tail.
            let plan = DamagePlan::between_in(geometry, &previous, &current);
            check!(plan.is_full());
            check_eq!(
                plan.regions().first().checked()?.rows().map(u16::from_be_bytes),
                [0, geometry.height() - 1]
            );
            let mut panel = previous;
            apply(&mut panel, &current, &plan)?;
            check!(panel == current);
        }
        Ok(())
    }
}
