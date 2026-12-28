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
use dashboard_host_validation::display::damage::{DamagePlan, PanelHistory, Region};
use dashboard_host_validation::display::pipeline::{BufferId, FrameToken};
use dashboard_host_validation::display::{FrameBuffer, HEIGHT, WIDTH};

/// Copies RGB565 pixels from `source` into modeled `panel` using `plan` windows and row strides.
/// Panics on inconsistent payload lengths or out-of-buffer regions; untouched pixels remain unchanged.
fn apply(
    panel: &mut FrameBuffer,
    source: &FrameBuffer,
    plan: &DamagePlan,
) {
    // Emulate CASET/RASET/RAMWR, consuming the same stride iterator as the driver.
    for region in plan.regions() {
        let [x0, x1] = region.columns().map(u16::from_be_bytes);
        let [y0, y1] = region.rows().map(u16::from_be_bytes);
        let bytes: Vec<u8> = region
            .payload_ranges()
            .flat_map(|r| source[r].iter().copied())
            .collect();
        assert_eq!(bytes.len(), usize::from(x1 - x0 + 1) * usize::from(y1 - y0 + 1) * 2);
        let mut pixels = bytes.as_chunks::<2>().0.iter();
        for y in y0..=y1 {
            for x in x0..=x1 {
                let at = (usize::from(y) * usize::from(plan.geometry().width()) + usize::from(x)) * 2;
                panel[at..at + 2].copy_from_slice(pixels.next().unwrap());
            }
        }
        assert!(pixels.next().is_none());
    }
}

/// Invalid extents reject; inclusive panel coordinates preserve row strides at the bottom-right edge.
#[test]
fn valid_regions_use_inclusive_panel_addresses_and_never_flatten_strided_rows() {
    for invalid in [
        (0, 0, 0, 1),
        (0, 0, 1, 0),
        (319, 239, 2, 1),
        (320, 0, 1, 1),
        (u16::MAX, 1, u16::MAX, 1),
    ] {
        assert!(Region::new(invalid.0, invalid.1, invalid.2, invalid.3).is_none());
    }
    let region = Region::new(319, 237, 1, 3).unwrap();
    assert_eq!(region.columns(), [319u16.to_be_bytes(); 2]);
    assert_eq!(region.rows(), [237u16.to_be_bytes(), 239u16.to_be_bytes()]);
    assert_eq!(
        region.payload_ranges().collect::<Vec<_>>(),
        vec![152318..152320, 152958..152960, 153598..153600]
    );
    assert_eq!(Region::full().payload_ranges().collect::<Vec<_>>(), vec![0..153600]);
}

/// Identical frames produce no bytes; dense changes fall back to one full 153,600-byte transfer.
#[test]
fn stationary_panel_sends_nothing_and_dense_changes_fall_back_to_full() {
    let a = Box::new(FrameBuffer::new());
    let mut b = Box::new(FrameBuffer::new());
    let plan = DamagePlan::between(&a, &b);
    assert!(plan.is_empty());
    assert_eq!(plan.bytes(), 0);
    b.fill(0x55);
    let plan = DamagePlan::between(&a, &b);
    assert!(plan.is_full());
    assert_eq!(plan.bytes(), 153600);
    assert_eq!(plan.transfer_count(), 1);
}

/// Sparse vertical stripes exceeding the transfer-start budget collapse to a single full transfer.
#[test]
fn thin_vertical_stripes_cannot_create_thousands_of_dma_starts() {
    let previous = Box::<FrameBuffer>::default();
    let mut current = Box::<FrameBuffer>::default();
    for y in 0..HEIGHT {
        for x in (0..WIDTH).step_by(32) {
            current[(y * WIDTH + x) * 2] = 0xFF;
        }
    }
    let plan = DamagePlan::between(&previous, &current);
    assert!(plan.is_full());
    assert_eq!(plan.transfer_count(), 1);
}

/// Corner and interior changes in both RGB565 bytes reconstruct exact panel contents through partial plans.
#[test]
fn every_corner_and_rgb565_byte_produces_exact_panel_content() {
    let mut panel = Box::new(FrameBuffer::new());
    let mut next = Box::new(FrameBuffer::new());
    for (x, y) in [(0, 0), (319, 0), (0, 239), (319, 239), (17, 29), (254, 128)] {
        let at = (y * WIDTH + x) * 2;
        next[at] = 0xA5;
        next[at + 1] = 0x5A;
        let plan = DamagePlan::between(&panel, &next);
        assert!(plan.bytes() < 153600);
        apply(&mut panel, &next, &plan);
        assert!(panel == next);
    }
}

/// Deterministic randomized changes preserve every pixel within sixteen windows and full-frame byte limits.
#[test]
fn randomized_damage_union_and_window_budget_never_lose_a_pixel() {
    let mut panel = Box::new(FrameBuffer::new());
    let mut next = Box::new(FrameBuffer::new());
    let mut seed = 0x1928_2350u32;
    for frame in 0..250 {
        for _ in 0..(frame % 71) {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let at = seed as usize % (WIDTH * HEIGHT) * 2;
            next[at] = (seed >> 16) as u8;
            next[at + 1] = (seed >> 24) as u8;
        }
        let plan = DamagePlan::between(&panel, &next);
        assert!(plan.regions().len() <= 16);
        assert!(plan.bytes() <= 153600);
        apply(&mut panel, &next, &plan);
        assert!(panel == next, "frame {frame}");
    }
}

/// Both bytes at every horizontal band's corner select exactly one 16-by-16 tile and reconstruct it.
#[test]
fn first_and_last_bytes_of_every_tile_band_reconstruct_exact_pixels() {
    let previous = Box::<FrameBuffer>::default();
    let mut next = Box::<FrameBuffer>::default();
    let mut panel = Box::<FrameBuffer>::default();
    for band_y in (0..HEIGHT).step_by(16) {
        for (x, y) in [(0, band_y), (319, band_y), (0, band_y + 15), (319, band_y + 15)] {
            for byte in 0..2 {
                let at = (y * WIDTH + x) * 2 + byte;
                next[at] = 0x80;
                let plan = DamagePlan::between(&previous, &next);
                assert_eq!(
                    plan.regions(),
                    &[Region::new((x / 16 * 16) as u16, band_y as u16, 16, 16).unwrap()]
                );
                apply(&mut panel, &next, &plan);
                assert!(panel == next, "pixel ({x}, {y}), byte {byte}");
                next[at] = 0;
                panel[at] = 0;
            }
        }
    }
}

/// Returns an unchecked fixture token combining physical `buffer` and monotonic `sequence` identity.
fn token(
    buffer: BufferId,
    sequence: u64,
) -> FrameToken {
    FrameToken { buffer, sequence }
}

/// Partial updates require the exact completed, unmodified buffer generation; stale identities reject.
#[test]
fn partial_base_must_be_the_exact_completed_and_unmodified_generation() {
    let (a1, b2, a3) = (
        token(BufferId::First, 1),
        token(BufferId::Second, 2),
        token(BufferId::First, 3),
    );
    let mut history = PanelHistory::new();
    assert_eq!(history.reference(), None);
    history.begin_render(a1).unwrap();
    assert!(history.queue(a1, Some(b2)).is_err());
    history.queue(a1, None).unwrap();
    assert!(history.complete(b2).is_err());
    assert!(history.begin_render(a3).is_err()); // A is still DMA-owned.
    history.complete(a1).unwrap();
    assert_eq!(history.reference(), Some(a1));
    assert!(history.complete(a1).is_err());
    history.begin_render(b2).unwrap();
    assert!(history.queue(b2, Some(a3)).is_err());
    history.queue(b2, Some(a1)).unwrap();
    history.begin_render(a3).unwrap(); // B is in flight, A may be rendered.
    assert_eq!(history.reference(), None);
    assert!(history.complete(a1).is_err());
    history.complete(b2).unwrap();
    assert_eq!(history.reference(), Some(b2));
    history.queue(a3, Some(b2)).unwrap();
    history.complete(a3).unwrap();
    assert_eq!(history.reference(), Some(a3));
    assert!(history.begin_render(a1).is_err());
}

/// Repeated unsubmitted renders on the other buffer retain the last completed panel generation.
#[test]
fn stationary_render_can_repeat_without_changing_the_panel_generation() {
    let mut history = PanelHistory::new();
    let a1 = token(BufferId::First, 1);
    history.begin_render(a1).unwrap();
    history.queue(a1, None).unwrap();
    history.complete(a1).unwrap();
    for sequence in 2..100 {
        history.begin_render(token(BufferId::Second, sequence)).unwrap();
        assert_eq!(history.reference(), Some(a1));
    }
    assert!(history.begin_render(token(BufferId::Second, 0)).is_err());
    assert_eq!(history.reference(), Some(a1));
}

/// Only Ready storage can be discarded; rendering, queued, in-flight and already-free states reject.
#[test]
fn only_ready_frames_can_be_discarded_without_a_transfer() {
    use dashboard_host_validation::display::pipeline::{BufferState, FrameLifecycle};
    let mut lifecycle = FrameLifecycle::new();
    let a = lifecycle.begin(BufferId::First).unwrap();
    assert!(lifecycle.discard(a).is_err());
    lifecycle.ready(a).unwrap();
    lifecycle.discard(a).unwrap();
    assert_eq!(lifecycle.state(BufferId::First), BufferState::Free);
    assert!(lifecycle.discard(a).is_err());
    let next = lifecycle.begin(BufferId::First).unwrap();
    lifecycle.ready(next).unwrap();
    lifecycle.queue(next).unwrap();
    assert!(lifecycle.discard(next).is_err());
    lifecycle.started(next).unwrap();
    assert!(lifecycle.discard(next).is_err());
}

/// Portrait bottom-row changes use 240-pixel strides and stay inside the fixed framebuffer capacity.
#[test]
fn portrait_damage_covers_bottom_row_and_uses_bounded_stride() {
    use dashboard_config::Geometry;
    let geometry = Geometry::Portrait;
    assert!(Region::new_in(geometry, 239, 319, 2, 1).is_none());
    assert!(Region::new_in(geometry, 0, 320, 1, 1).is_none());
    let region = Region::new_in(geometry, 239, 317, 1, 3).unwrap();
    assert_eq!(
        region.payload_ranges().collect::<Vec<_>>(),
        vec![152638..152640, 153118..153120, 153598..153600]
    );
    let previous = Box::<FrameBuffer>::default();
    let mut current = Box::<FrameBuffer>::default();
    current[153599] = 1;
    let plan = DamagePlan::between_in(geometry, &previous, &current);
    assert_eq!(plan.geometry(), geometry);
    assert_eq!(plan.regions(), &[Region::new_in(geometry, 224, 304, 16, 16).unwrap()]);
    assert!(
        plan.regions()
            .iter()
            .flat_map(|r| r.payload_ranges())
            .all(|r| r.end <= 153600)
    );
    let full = DamagePlan::full_in(geometry);
    assert!(full.is_full());
    assert_eq!(full.transfer_count(), 1);
    assert_eq!(full.bytes(), 153600);
}

/// Orientation changes invalidate partial bases even for identical pixels until a full frame completes.
#[test]
fn changed_orientation_requires_full_base_even_for_identical_black_pixels() {
    use dashboard_config::Orientation;
    use dashboard_host_validation::display::damage::GenerationError;
    let mut history = PanelHistory::new();
    let a = token(BufferId::First, 1);
    let b = token(BufferId::Second, 2);
    history.begin_render_in(a, Orientation::Landscape).unwrap();
    history.queue(a, None).unwrap();
    history.complete(a).unwrap();
    history.begin_render_in(b, Orientation::Portrait).unwrap();
    assert_eq!(history.reference_for(Orientation::Portrait), None);
    assert_eq!(history.queue(b, Some(a)), Err(GenerationError::WrongBase));
    history.queue(b, None).unwrap();
    assert_eq!(history.panel_orientation(), Some(Orientation::Landscape));
    assert!(history.complete(a).is_err());
    history.complete(b).unwrap();
    assert_eq!(history.panel_orientation(), Some(Orientation::Portrait));
    assert_eq!(history.reference_for(Orientation::Portrait), Some(b));
    assert_eq!(history.reference_for(Orientation::PortraitInverted), None);
}

/// Both geometries reconstruct tile boundaries and random unions within sixteen windows and 128 starts.
#[test]
fn both_geometries_reconstruct_every_tile_boundary_and_random_union() {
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
                    next[at + 1] = 0x91;
                    let plan = DamagePlan::between_in(geometry, &previous, &next);
                    assert_eq!(
                        plan.regions(),
                        &[Region::new_in(geometry, x as u16, y as u16, 16, 16).unwrap()]
                    );
                    let mut panel = Box::<FrameBuffer>::default();
                    apply(&mut panel, &next, &plan);
                    assert!(panel == next);
                    next[at + 1] = 0;
                }
            }
        }
        let mut panel = Box::<FrameBuffer>::default();
        let mut seed = 0x2350u32;
        for count in 0..100 {
            for _ in 0..count {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                next[seed as usize % 153600] = (seed >> 24) as u8;
            }
            let plan = DamagePlan::between_in(geometry, &panel, &next);
            assert!(plan.regions().len() <= 16 && plan.transfer_count() <= 128);
            apply(&mut panel, &next, &plan);
            assert!(panel == next);
        }
        let band = Region::new_in(geometry, 0, geometry.height() - 16, geometry.width(), 16).unwrap();
        assert_eq!(
            band.payload_ranges().collect::<Vec<_>>(),
            vec![153600 - width * 16 * 2..153600]
        );
    }
}

/// Target orientation follows the queued transfer while completed orientation awaits its acknowledgment.
#[test]
fn render_transition_follows_pending_orientation_before_old_completion() {
    use dashboard_config::Orientation;
    let mut history = PanelHistory::new();
    let a = token(BufferId::First, 1);
    let b = token(BufferId::Second, 2);
    history.begin_render_in(a, Orientation::Landscape).unwrap();
    history.queue(a, None).unwrap();
    history.complete(a).unwrap();
    history.begin_render_in(b, Orientation::Portrait).unwrap();
    assert_eq!(history.target_orientation(), Some(Orientation::Landscape));
    history.queue(b, None).unwrap();
    assert_eq!(history.target_orientation(), Some(Orientation::Portrait));
    let next = token(BufferId::First, 3);
    history.begin_render_in(next, Orientation::Landscape).unwrap();
    assert_eq!(history.target_orientation(), Some(Orientation::Portrait));
    history.complete(b).unwrap();
    assert_eq!(history.target_orientation(), Some(Orientation::Portrait));
}

/// Region storage remains six bytes, preserving the plan-copy size assumption used by image admission.
#[test]
fn oriented_regions_fit_the_vehicle_trace_storage_budget() {
    // Plans are copied into the producer/consumer futures and channel slots.
    // Six-byte rectangles meet the 64 KiB core0 headroom requirement with tracing.
    assert_eq!(size_of::<Region>(), 6);
}

/// Every origin preserves inclusive endpoints, exact byte counts and geometry-specific strides.
#[test]
fn every_region_origin_preserves_orientation_stride_and_inclusive_addresses() {
    use dashboard_config::Geometry;
    for geometry in [Geometry::Landscape, Geometry::Portrait] {
        for y in 0..geometry.height() {
            for x in 0..geometry.width() {
                for (width, height) in [(1, 1), (geometry.width() - x, geometry.height() - y)] {
                    let region = Region::new_in(geometry, x, y, width, height).unwrap();
                    assert_eq!(region.columns().map(u16::from_be_bytes), [x, x + width - 1]);
                    assert_eq!(region.rows().map(u16::from_be_bytes), [y, y + height - 1]);
                    let ranges: Vec<_> = region.payload_ranges().collect();
                    let start = (usize::from(y) * usize::from(geometry.width()) + usize::from(x)) * 2;
                    assert_eq!(ranges[0].start, start);
                    assert_eq!(ranges.iter().map(|range| range.len()).sum::<usize>(), region.bytes());
                    if width == geometry.width() {
                        assert_eq!(ranges, vec![start..start + region.bytes()]);
                    } else {
                        assert_eq!(ranges.len(), usize::from(height));
                        for (row, range) in ranges.iter().enumerate() {
                            assert_eq!(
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
            assert!(Region::new_in(geometry, x, 0, 1, 1).is_none());
        }
    }
}

/// Invalid wide extents reject before narrowing; tall merged stripes retain the full portrait tail.
#[test]
fn merged_native_height_and_rejected_extents_never_narrow_before_validation() {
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
            assert!(Region::new_in(geometry, x, y, width, height).is_none());
        }
        let previous = Box::<FrameBuffer>::default();
        let mut current = Box::<FrameBuffer>::default();
        for y in 0..usize::from(geometry.height()) {
            current[y * usize::from(geometry.width()) * 2] = 0xAB;
        }
        // A vertically merged narrow stripe exceeds the DMA-start budget.
        // In portrait its height crosses 255; truncation would miss the tail.
        let plan = DamagePlan::between_in(geometry, &previous, &current);
        assert!(plan.is_full());
        assert_eq!(
            plan.regions()[0].rows().map(u16::from_be_bytes),
            [0, geometry.height() - 1]
        );
        let mut panel = previous;
        apply(&mut panel, &current, &plan);
        assert!(panel == current);
    }
}
