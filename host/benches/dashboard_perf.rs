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
//! Verified host CPU workloads for shared rendering, acquisition, transport and ownership models.
//! These timings exclude physical bus latency, target scheduling and panel scanout unless explicitly modeled.
#[path = "registration/batch.rs"]
pub mod batch;
#[path = "registration/cases.rs"]
pub mod registration;
use core::hint::black_box;
use core::ops::ControlFlow::{Break, Continue};
use core::ptr::from_ref;
use core::time::Duration;
use std::io::stderr;

use criterion::{Criterion, Throughput, criterion_group, criterion_main};
use dashboard_host_validation::acquisition::{AcquisitionModel, DashboardSnapshot};
use dashboard_host_validation::dashboard::{DashboardCache, DashboardScene};
use dashboard_host_validation::diagnostics::client::{Client, Event};
use dashboard_host_validation::diagnostics::isotp::{IsoTpRx, RxEvent};
use dashboard_host_validation::diagnostics::longan::Rx12;
use dashboard_host_validation::diagnostics::request::{Reply, Request};
use dashboard_host_validation::diagnostics::session::Session;
use dashboard_host_validation::diagnostics::{CanFrame, obd};
use dashboard_host_validation::display::damage::DamagePlan;
use dashboard_host_validation::input_model::EncoderEvents;
use dashboard_host_validation::render::FpsMode;
use dashboard_host_validation::renderer::St7789Renderer;
use dashboard_host_validation::samples::{Quantity, Sample, Source};
use dashboard_host_validation::sensor_state::SensorState;
use dashboard_host_validation::vehicle_status::VehicleStatus;
use dashboard_host_validation::{AlignedFrame, FRAME_BYTES, primitives, widgets};
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::watch::Watch;
use embedded_graphics::pixelcolor::Rgb565;
use embedded_graphics::prelude::*;
use embedded_graphics::primitives::Rectangle;

use self::registration::{Series, measured};
use crate::batch::batched;
use crate::registration::Fixture as _;

#[path = "../../firmware/vendor/embassy-rp/src/uart/buffered_io.rs"]
pub mod uart_io;

/// Registers full RGB565 clear and left-clipped contiguous fill workloads with Criterion `suite`.
///
/// # Panics
/// The frame byte count must fit the throughput counter and the clipped fill must succeed.
fn framebuffer(suite: &mut Criterion) {
    let mut run = || -> Result<(), String> {
        let mut frame = AlignedFrame::boxed();
        {
            let mut owner = suite.benchmark_group("framebuffer");
            let mut group = Series::new(Some(&mut owner));
            let frame_bytes = u64::try_from(FRAME_BYTES).checked()?;
            group.configure(|settings| settings.throughput(Throughput::Bytes(frame_bytes)));
            group.bench_function("clear_full", |bencher| {
                bencher.iter(|| {
                    St7789Renderer::new(&mut frame.0).clear_buffer(black_box(Rgb565::BLUE));
                    black_box(&frame.0).as_ptr()
                });
            });
            drop(group);
            owner.finish();
        }

        let rect = Rectangle::new(Point::new(-8, 40), Size::new(128, 80));
        {
            let mut clipped_owner = suite.benchmark_group("clipped_contiguous");
            let mut clipped_group = Series::new(Some(&mut clipped_owner));
            clipped_group.configure(|settings| settings.throughput(Throughput::Elements(128 * 80)));
            clipped_group.bench_function("left_8_px", |bencher| {
                bencher.iter(|| {
                    measured(|| {
                        let colors = (0_i32..128_i32 * 80_i32).map(|i| {
                            if black_box(i) & 1_i32 == 0_i32 {
                                Rgb565::RED
                            } else {
                                Rgb565::BLUE
                            }
                        });
                        St7789Renderer::new(&mut frame.0)
                            .fill_contiguous(black_box(&rect), colors)
                            .checked()?;
                        Ok(black_box(&frame.0).as_ptr())
                    });
                });
            });
            drop(clipped_group);
            clipped_owner.finish();
        }
        Ok(())
    };
    assert_eq!(run(), Ok(()), "framebuffer fixture");
}

/// Registers boost-cell, fixed graph and continuously timestamped sensor-update workloads with `suite`.
///
/// # Panics
/// All sample indices must address the fixed graph and history traces.
fn widgets_and_history(suite: &mut Criterion) {
    let mut run = || -> Result<(), String> {
        let mut series = Series::new(Some(suite));
        let mut frame = AlignedFrame::boxed();
        series.bench_function("boost_cell/psi_peak", |bencher| {
            bencher.iter(|| {
                widgets::draw_boost_cell(
                    &mut St7789Renderer::new(&mut frame.0),
                    widgets::CellBounds {
                        left: 0,
                        top: 26,
                        width: 80,
                        height: 107,
                    },
                    black_box(1.0),
                    black_box(2.0),
                    widgets::BoostDisplay {
                        show_psi: true,
                        show_easter_egg: false,
                        blink_on: true,
                        shake_offset: 0,
                    },
                );
                black_box(&frame.0).as_ptr()
            });
        });

        let mut samples = [0.0_f32; 60];
        for (index, sample) in samples.iter_mut().enumerate() {
            *sample = (f32::from(u8::try_from(index).checked()?) * 0.37).rem_euclid(2.5);
        }
        samples[59] = 3.0;
        series.bench_function("mini_graph/60_samples_newest_impulse", |bencher| {
            bencher.iter(|| {
                primitives::draw_mini_graph(
                    &mut St7789Renderer::new(&mut frame.0),
                    Rectangle::new(Point::new(0, 0), Size::new(64, 20)),
                    primitives::GraphRing {
                        buffer: black_box(&samples),
                        capacity: 60,
                        start: 0,
                        count: 60,
                    },
                    (0.0, 3.0),
                    |_| Rgb565::WHITE,
                );
                black_box(&frame.0).as_ptr()
            });
        });

        let mut state = SensorState::new();
        let mut sample_index = 0_usize;
        let mut sample_clock_ms = 0_u64;
        let trace = [0.2_f32, 0.8, 1.1, 2.0, 0.4, -0.3, 1.5, 0.7];
        series.bench_function("sensor_state/next_measurement_update", |bencher| {
            bencher.iter(|| {
                measured(|| {
                    let advanced = state.update_at(
                        black_box(*trace.get(sample_index & 7).checked()?),
                        false,
                        sample_clock_ms,
                    );
                    sample_index = sample_index.wrapping_add(1);
                    sample_clock_ms = sample_clock_ms.wrapping_add(16);
                    Ok((advanced, black_box(state.get_average())))
                });
            });
        });
        drop(series);
        Ok(())
    };
    assert_eq!(run(), Ok(()), "widgets_and_history fixture");
}

/// Registers typed/batch acquisition snapshots and synchronous watch-copy roundtrips with `suite`.
/// Sample sequence/time advance per iteration; fixture admission or watch delivery failure panics.
///
/// # Panics
/// Ingestion must succeed and the sole receiver must observe each publication.
fn acquisition(suite: &mut Criterion) {
    let mut run = || -> Result<(), String> {
        let mut series = Series::new(Some(suite));
        let mut vehicle = AcquisitionModel::new();
        let mut sequence = 0_u64;
        series.bench_function("acquisition/typed_sample_and_snapshot", |bencher| {
            bencher.iter(|| {
                measured(|| {
                    sequence = sequence.strict_add(1);
                    let sample = Sample {
                        value: Quantity::CoolantC(black_box(95.0)),
                        received_at_ms: sequence.strict_mul(10),
                        sequence,
                        source: Source::Obd { ecu: 0x7E8, pid: 0x05 },
                    };
                    vehicle
                        .ingest_sample(black_box(sample), sequence.strict_mul(10))
                        .checked()?;
                    Ok(black_box(vehicle.snapshot()))
                });
            });
        });
        let mut model = AcquisitionModel::demo();
        let mut at = 0_u64;
        series.bench_function("acquisition/batch_and_snapshot", |bencher| {
            bencher.iter(|| {
                let accepted = model.ingest_batch(black_box([1.5, 90.0, 95.0, 80.0, 30.0, 750.0, 13.8, 1.0]), at);
                at = at.strict_add(10);
                (accepted, black_box(model.snapshot()))
            });
        });
        let watch = Watch::<CriticalSectionRawMutex, DashboardSnapshot, 1>::new();
        let mut receiver = watch.receiver().checked()?;
        let snapshot = model.snapshot();
        series.bench_function("acquisition/watch_copy_roundtrip", |bencher| {
            bencher.iter(|| {
                measured(|| {
                    watch.sender().send(black_box(snapshot));
                    Ok(black_box(receiver.try_changed().checked()?))
                });
            });
        });
        drop(series);
        Ok(())
    };
    assert_eq!(run(), Ok(()), "acquisition fixture");
}

/// Registers fixed stationary/cell/dense/boundary damage scans with `suite` after asserting exact planned byte counts.
///
/// # Panics
/// Every mutation must fit the buffer and produce exactly the prescribed byte count.
fn damage_planning(suite: &mut Criterion) {
    let mut run = || -> Result<(), String> {
        let previous = AlignedFrame::boxed();
        let mut current = AlignedFrame::boxed();
        for (label, mode) in [
            ("stationary", 0_i32),
            ("one_cell", 1_i32),
            ("dense", 2_i32),
            ("first_byte", 3_i32),
            ("last_byte", 4_i32),
            ("last_byte_each_band", 5_i32),
        ] {
            current.0.fill(0);
            if mode == 1_i32 {
                for y in 32_usize..128 {
                    for x in 160..240 {
                        *current
                            .0
                            .get_mut(y.strict_mul(320).strict_add(x).strict_mul(2))
                            .checked()? = 0xF8;
                    }
                }
            } else if mode == 2_i32 {
                current.0.fill(0xFF);
            } else if mode == 3_i32 {
                *current.0.first_mut().checked()? = 0x80;
            } else if mode == 4_i32 {
                *current.0.last_mut().checked()? = 0x80;
            } else if mode == 5_i32 {
                for end in (16 * 320 * 2..=FRAME_BYTES).step_by(16 * 320 * 2) {
                    *current.0.get_mut(end.strict_sub(1)).checked()? = 0x80;
                }
            } else {
                assert_eq!(mode, 0_i32, "stationary damage fixture");
            }
            let plan = DamagePlan::between(&previous.0, &current.0);
            let expected_bytes = match mode {
                0_i32 => 0,
                1_i32 => 80 * 96 * 2,
                3_i32 | 4_i32 => 16 * 16 * 2,
                // The tall last-column region exceeds the bounded row-start budget.
                _ => FRAME_BYTES,
            };
            assert_eq!(plan.bytes(), expected_bytes, "damage preflight: {label}");
            Series::new(Some(suite)).bench_function(format!("damage/{label}"), |bencher| {
                bencher.iter(|| black_box(DamagePlan::between(black_box(&previous.0), black_box(&current.0))));
            });
        }
        Ok(())
    };
    assert_eq!(run(), Ok(()), "damage_planning fixture");
}

/// Registers full/stationary-retained and alternating snapshot renders with `suite`, keeping acquisition outside
/// timing. Each alternating path begins with independent initialized pixels and cache state.
///
/// # Panics
/// Acquisition must preserve companion channels and retained drawing must match a full render.
fn dashboard_scene(suite: &mut Criterion) {
    let mut run = || -> Result<(), String> {
        let mut series = Series::new(Some(suite));
        let mut model = AcquisitionModel::demo();
        for sample in 0_u64..200 {
            assert!(
                model.ingest_batch([1.2, 90.0, 95.0, 80.0, 30.0, 750.0, 13.8, 1.0], sample.strict_mul(10)),
                "fresh fixture data"
            );
        }
        let snapshot = model.snapshot();
        let scene = DashboardScene {
            readings: None,
            layout: None,
            measurements: &snapshot,
            now_ms: 2000,
            status: VehicleStatus::Demo,
            blink_on: true,
            boost_psi: false,
            fps_mode: FpsMode::Off,
            fps_instant: 40.0,
            fps_average: 39.0,
            backgrounds: [Rgb565::BLACK; 8],
            overlay: None,
        };
        let mut frame = AlignedFrame::boxed();
        series.bench_function("scene/full_dashboard", |bencher| {
            bencher.iter(|| {
                black_box(&scene).draw_full(&mut St7789Renderer::new(&mut frame.0));
                black_box(&frame.0).as_ptr()
            });
        });
        let mut cache = DashboardCache::new();
        assert!(
            cache.draw(&mut St7789Renderer::new(&mut frame.0), 0, &scene).clear,
            "initial render clears"
        );
        series.bench_function("scene/retained_stationary", |bencher| {
            bencher.iter(|| {
                let redraw = cache.draw(&mut St7789Renderer::new(&mut frame.0), 0, black_box(&scene));
                (redraw, black_box(&frame.0).as_ptr())
            });
        });
        // Demo batch admission ignores NaNs, preserving all seven companion channels.
        // Only boost changes; acquisition remains outside timing for both renderers.
        assert!(
            model.ingest_batch(
                [
                    1.7,
                    f32::NAN,
                    f32::NAN,
                    f32::NAN,
                    f32::NAN,
                    f32::NAN,
                    f32::NAN,
                    f32::NAN,
                ],
                2000,
            ),
            "fresh fixture data"
        );
        let alternate = model.snapshot();
        for index in 1..8 {
            assert_eq!(
                alternate.sensors().get(index).checked()?,
                snapshot.sensors().get(index).checked()?,
                "sensor history unchanged"
            );
            assert_eq!(
                alternate.metadata().get(index).checked()?,
                snapshot.metadata().get(index).checked()?,
                "sample metadata unchanged"
            );
        }
        let alternate_scene = DashboardScene {
            measurements: &alternate,
            ..scene
        };
        let mut reference = AlignedFrame::boxed();
        let redraw = cache.draw(&mut St7789Renderer::new(&mut frame.0), 0, &alternate_scene);
        assert_eq!(redraw.cells, 1, "one-cell benchmark fixture");
        alternate_scene.draw_full(&mut St7789Renderer::new(&mut reference.0));
        assert!(frame.0 == reference.0, "one-cell retained/full pixel parity");
        alternating(&mut series, &scene, &alternate);
        drop(series);
        Ok(())
    };
    assert_eq!(run(), Ok(()), "dashboard_scene fixture");
}

/// Registers RX12 parsing, single-frame OBD decoding and 128-byte ISO-TP assembly with `suite` using synthetic frames.
/// Fixture protocol errors panic; no adapter/ECU transmission occurs.
///
/// # Panics
/// Record parsing, flow control or payload completion outside the scripted sequence fails the case.
fn protocol(suite: &mut Criterion) {
    let mut run = || -> Result<(), String> {
        let mut series = Series::new(Some(suite));
        let mut rx12 = Rx12::new();
        assert_eq!(rx12.confirm_boundary(), Ok(1), "initial record boundary");
        series.bench_function("protocol/rx12_record", |bencher| {
            bencher.iter(|| {
                measured(|| {
                    let mut completed = None;
                    for byte in black_box([0, 0, 7, 0xE8, 4, 0x41, 0x42, 0x36, 0xB0, 0, 0, 0]) {
                        if let Some(record) = black_box(rx12.push(byte).checked()?) {
                            assert!(completed.replace(record).is_none(), "one RX12 record");
                        }
                    }
                    Ok(completed)
                });
            });
        });
        let sf = CanFrame::new(0x7E8, &[4, 0x41, 0x42, 0x36, 0xB0, 0, 0, 0]).checked()?;
        series.bench_function("protocol/single_frame_obd", |bencher| {
            bencher.iter(|| {
                measured(|| {
                    let mut rx = IsoTpRx::new();
                    rx.begin(0x7E8, 1, 0, 100).checked()?;
                    let Break(payload) = rx.on_frame(black_box(&sf), 1, 1).checked()? else {
                        return Err("single frame must complete".to_owned());
                    };
                    let Reply::Positive(bytes) = Request::Obd(0x42).reply(payload.as_slice()).checked()? else {
                        return Err("expected positive service reply".to_owned());
                    };
                    Ok(black_box(obd::decode(0x42, bytes).checked()?))
                });
            });
        });
        let first = CanFrame::new(0x7E8, &[0x10, 128, 0x62, 0xF1, 0x90, 1, 2, 3]).checked()?;
        let subsequent: Vec<_> = (0_u8..18)
            .map(|i| CanFrame::new(0x7E8, &[0x20 | (i.strict_add(1) & 15), 4, 5, 6, 7, 8, 9, 10]).checked())
            .collect::<Result<_, _>>()?;
        series.bench_function("protocol/isotp_128_bytes", |bencher| {
            bencher.iter(|| {
                measured(|| {
                    let mut rx = IsoTpRx::new();
                    rx.begin(0x7E8, 1, 0, 1000).checked()?;
                    assert!(
                        matches!(
                            black_box(rx.on_frame(black_box(&first), 1, 0).checked()?),
                            Continue(RxEvent::FlowControl(_))
                        ),
                        "first frame needs CTS"
                    );
                    rx.flow_control_sent(0).checked()?;
                    for (i, frame) in subsequent.iter().enumerate() {
                        let now = u64::try_from(i).checked()?.strict_add(1).strict_mul(5);
                        let event = rx.on_frame(black_box(frame), 1, now).checked()?;
                        match black_box(event) {
                            Continue(RxEvent::FlowControl(_)) => rx.flow_control_sent(now).checked()?,
                            Continue(RxEvent::Pending) => assert!(i < 17, "last frame must complete"),
                            Break(payload) => assert_eq!((i, payload.len()), (17, 128), "complete reassembly"),
                            Continue(RxEvent::Ignored | RxEvent::Overflow(_)) => {
                                return Err("unexpected control state".to_owned());
                            }
                        }
                    }
                    Ok(())
                });
            });
        });
        drop(series);
        Ok(())
    };
    assert_eq!(run(), Ok(()), "protocol fixture");
}

/// Registers complete client single/multiframe transactions with `suite`, including immediate flow-control
/// acknowledgments.
///
/// Monotonic synthetic times advance per iteration; protocol reports failures at setup.
///
/// # Panics
/// The client must acknowledge each token and finish with the expected payload.
fn diagnostic_client(suite: &mut Criterion) {
    let mut run = || -> Result<(), String> {
        let mut series = Series::new(Some(suite));
        let mut client = Client::new(0x7E0, 0x7E8, 1).checked()?;
        let mut now = 0;
        let sf = CanFrame::new(0x7E8, &[4, 0x41, 0x42, 0x36, 0xB0, 0, 0, 0]).checked()?;
        series.bench_function("client/single_frame_obd", |bencher| {
            bencher.iter(|| {
                measured(|| {
                    let tx = client.start(black_box(Request::Obd(0x42)), now).checked()?;
                    assert_eq!(
                        black_box(client.tx_completed(tx.token, now.strict_add(1))),
                        Ok(Event::Ignored),
                        "complete UART token"
                    );
                    let Break(reply) = client.receive(black_box(&sf), 1, now.strict_add(2)).checked()? else {
                        return Err("single frame client exchange must finish".to_owned());
                    };
                    let decoded = black_box(obd::decode(0x42, reply.bytes.as_slice()).checked()?);
                    now = now.strict_add(100);
                    Ok(decoded)
                });
            });
        });
        let first = CanFrame::new(0x7E8, &[0x10, 128, 0x62, 0xF1, 0x90, 1, 2, 3]).checked()?;
        let subsequent: Vec<_> = (0_u8..18)
            .map(|i| CanFrame::new(0x7E8, &[0x20 | (i.strict_add(1) & 15), 4, 5, 6, 7, 8, 9, 10]).checked())
            .collect::<Result<_, _>>()?;
        series.bench_function("client/isotp_128_bytes", |bencher| {
            bencher.iter(|| {
                measured(|| {
                    let tx = client.start(black_box(Request::ReadDid(0xF190)), now).checked()?;
                    assert_eq!(
                        black_box(client.tx_completed(tx.token, now.strict_add(1))),
                        Ok(Event::Ignored),
                        "complete UART token"
                    );
                    let Continue(Event::FlowControl(fc)) =
                        client.receive(black_box(&first), 1, now.strict_add(2)).checked()?
                    else {
                        return Err("first frame requires CTS".to_owned());
                    };
                    assert_eq!(
                        black_box(client.tx_completed(fc.token, now.strict_add(3))),
                        Ok(Event::Ignored),
                        "complete UART token"
                    );
                    for (index, frame) in subsequent.iter().enumerate() {
                        let at = now.strict_add(u64::try_from(index).checked()?.strict_add(1).strict_mul(5));
                        let event = client.receive(black_box(frame), 1, at).checked()?;
                        match black_box(event) {
                            Continue(Event::FlowControl(block)) => {
                                assert_eq!(
                                    black_box(client.tx_completed(block.token, at.strict_add(1))),
                                    Ok(Event::Ignored),
                                    "block CTS"
                                );
                            }
                            Continue(Event::Pending) => assert!(index < 17, "last frame must complete"),
                            Break(response) => assert_eq!((index, response.bytes.len()), (17, 125), "DID payload"),
                            Continue(other) => return Err(format!("unexpected client event {other:?}")),
                        }
                    }
                    now = now.strict_add(100);
                    Ok(())
                });
            });
        });
        drop(series);
        Ok(())
    };
    assert_eq!(run(), Ok(()), "diagnostic_client fixture");
}

/// Registers coolant transaction/snapshot and diagnostic distribution-export workloads with `suite`.
///
/// Export uses a separately seeded fixed trace so earlier benchmark duration/filtering cannot change its work.
///
/// # Panics
/// Any rejected request, transmission or response in either trace fails the case.
fn vehicle_session(suite: &mut Criterion) {
    let mut run = || -> Result<(), String> {
        let mut series = Series::new(Some(suite));
        let mut session = Session::new(0x7E8, 1).checked()?;
        let discovery = session.poll(0).checked()?.checked()?;
        assert_eq!(
            session.tx_completed(discovery.token, 1),
            Ok(None),
            "single frame needs no FC"
        );
        assert_eq!(
            session.receive(&CanFrame::new(0x7E8, &[6, 0x41, 0, 8, 0, 0, 0, 0]).checked()?, 1, 2),
            Ok(None),
            "single frame needs no FC"
        );
        let coolant = CanFrame::new(0x7E8, &[3, 0x41, 5, 135, 0, 0, 0, 0]).checked()?;
        let mut now = 2_000;
        series.bench_function("session/coolant_transaction_and_snapshot", |bencher| {
            bencher.iter(|| {
                measured(|| {
                    let tx = session.poll(black_box(now)).checked()?.checked()?;
                    assert_eq!(
                        black_box(session.tx_completed(tx.token, now.strict_add(1))),
                        Ok(None),
                        "single frame needs no FC"
                    );
                    assert_eq!(
                        black_box(session.receive(black_box(&coolant), 1, now.strict_add(2))),
                        Ok(None),
                        "single frame needs no FC"
                    );
                    let snapshot = black_box(session.snapshot());
                    now = now.strict_add(2_000);
                    Ok(snapshot)
                });
            });
        });
        // Independent fixed seed: changing Criterion's filter or preceding run
        // length must not change this export workload.
        let mut export_session = Session::new(0x7E8, 1).checked()?;
        for step in 0..56_u64 {
            let seed_at = step.strict_mul(2_000);
            let tx = export_session.poll(seed_at).checked()?.checked()?;
            assert_eq!(
                export_session.tx_completed(tx.token, seed_at.strict_add(1)),
                Ok(None),
                "single frame needs no FC"
            );
            let pid = *tx.frame.data().get(2).checked()?;
            let value: &[u8] = match pid {
                0 => &[8, 2, 0, 1],
                0x20 => &[0, 0, 0, 1],
                0x40 => &[0x40, 0, 0, 0x10],
                0x42 => &[0x36, 0xB0],
                _ => &[130],
            };
            let mut bytes = [0_u8; 8];
            bytes[..3].copy_from_slice(&[u8::try_from(value.len()).checked()?.strict_add(2), 0x41, pid]);
            bytes
                .get_mut(3..3_usize.strict_add(value.len()))
                .checked()?
                .copy_from_slice(value);
            assert_eq!(
                export_session.receive(
                    &CanFrame::new(0x7E8, &bytes).checked()?,
                    1,
                    seed_at.strict_add(2).strict_add(step.rem_euclid(7).strict_mul(60))
                ),
                Ok(None),
                "single frame needs no FC"
            );
        }
        series.bench_function("session/diagnostic_distribution_export", |bencher| {
            bencher.iter(|| black_box(black_box(&export_session).telemetry()));
        });
        drop(series);
        Ok(())
    };
    assert_eq!(run(), Ok(()), "vehicle_session fixture");
}

/// Immediate synthetic command-response port for CPU-only vehicle service measurements.
#[path = "vehicle_port/cases.rs"]
pub mod vehicle_port;

/// Registers synthetic port/bootstrap/session/snapshot work with `suite` after verifying initial capability discovery.
///
/// # Panics
/// The scripted port must complete capability discovery exactly once.
fn vehicle_service(suite: &mut Criterion) {
    let mut run = || -> Result<(), String> {
        use core::task::{Context, Waker};

        use dashboard_host_validation::diagnostics::service::{Profile, ReceiveContract, Vehicle};

        let mut vehicle = Vehicle::new(
            vehicle_port::ScriptedPort::new(),
            Profile {
                responder: 0x7E8,
                receive: ReceiveContract::PaddedStandardDataDlc8,
            },
            0,
        )
        .checked()?;
        let mut cx = Context::from_waker(Waker::noop());
        for now in [0, 50, 51, 52, 53, 54, 55, 56] {
            vehicle.step(&mut cx, now);
        }
        assert_eq!(vehicle.link().diagnostics.completed, 1, "one complete exchange");
        let mut now = 2_000;
        Series::new(Some(suite)).bench_function("vehicle/coolant_io_session_snapshot", |bencher| {
            bencher.iter(|| {
                vehicle.step(&mut cx, black_box(now));
                vehicle.step(&mut cx, black_box(now.strict_add(1)));
                let snapshot = black_box(vehicle.snapshot());
                now = now.strict_add(2_000);
                snapshot
            });
        });
        Ok(())
    };
    assert_eq!(run(), Ok(()), "vehicle_service fixture");
}

/// Scoped storage and single-owner ring endpoints for software-only measurements.
#[path = "uart_fixture/cases.rs"]
pub mod uart_fixture;

/// Verify registration, backpressure, partial acceptance and software flush on
/// independent storage before timing the RX12 ring. Never touches UART hardware.
///
/// # Panics
///
/// A lost, reordered or prematurely flushed byte fails preflight.
fn verify_uart_ring() {
    use core::sync::atomic::{AtomicU8, Ordering};
    use core::task::{Context, Poll, Waker};

    use embassy_sync::waitqueue::AtomicWaker;
    let owner = AtomicU8::new(0);
    critical_section::with(|cs| uart_io::claim_irq_core(&owner, 0, cs));
    assert_eq!(owner.load(Ordering::Acquire), 1, "core zero owns the ring");
    let mut storage = [0; 4];
    let mut fixture = uart_fixture::Fixture::new(&mut storage);
    let (ring, mut reader, mut writer) = fixture.split();
    let waker = AtomicWaker::new();
    let cx = Context::from_waker(Waker::noop());
    let errors = AtomicU8::new(0);
    let mut kicks = 0_i32;
    assert_eq!(
        uart_io::poll_write(&mut writer, &waker, &cx, &[1, 2, 3, 4, 5], || {
            kicks = kicks.strict_add(1_i32);
        }),
        Poll::Ready(4),
        "bounded write"
    );
    assert_eq!(
        uart_io::try_write(&mut writer, &[5], || kicks = kicks.strict_add(1_i32)),
        Poll::Pending,
        "full ring"
    );
    assert_eq!(
        uart_io::poll_flush(ring, &waker, &cx, || kicks = kicks.strict_add(1_i32)),
        Poll::Pending,
        "queued bytes"
    );
    let mut sent = Vec::new();
    assert_eq!(
        uart_io::drain_tx(&mut reader, 2, |byte| {
            sent.push(byte);
            true
        }),
        2,
        "TX budget"
    );
    assert_eq!(sent, [1, 2], "TX order");
    assert_eq!(reader.pop_slice(), &[3, 4], "unconsumed prefix");
    uart_io::consume_rx(&mut reader, 1);
    let mut out = [0; 2];
    assert_eq!(
        uart_io::poll_read(&mut reader, &errors, &waker, &cx, &mut out, || {
            kicks = kicks.strict_add(1_i32);
        }),
        Poll::Ready(Ok(1)),
        "remaining RX byte"
    );
    assert_eq!(out, [4, 0], "only delivered data is written");
    assert_eq!(
        uart_io::poll_flush(ring, &waker, &cx, || kicks = kicks.strict_add(1_i32)),
        Poll::Ready(()),
        "software ring empty"
    );
    assert_eq!(kicks, 4_i32, "write, full retry, pending flush and RX rearm");
}

/// Registers RX12 ring copying with `suite`, retaining backing storage and one reader/writer for the entire workload.
/// No hardware FIFO or IRQ scheduling is measured; unexpected software read state panics.
///
/// # Panics
/// Every ring write must progress and the matching read must return the queued bytes.
fn uart_ring(suite: &mut Criterion) {
    use core::sync::atomic::AtomicU8;
    use core::task::Poll;
    let mut series = Series::new(Some(suite));

    verify_uart_ring();
    let mut storage = [0; 1024];
    let mut fixture = uart_fixture::Fixture::new(&mut storage);
    let (ring, mut reader, mut writer) = fixture.split();
    assert!(ring.is_empty(), "measurement starts on a fresh ring");
    let errors = AtomicU8::new(0);
    series.bench_function("uart/rx12_ring_copy", |bencher| {
        bencher.iter(|| {
            measured(|| {
                let input = black_box([0, 0, 7, 0xE8, 3, 0x41, 5, 135, 0, 0, 0, 0]);
                let mut at = 0;
                while at < input.len() {
                    let written = uart_io::fill_rx(&mut writer, &errors, 32, || {
                        let byte = input.get(at).copied()?;
                        at = at.strict_add(1);
                        Some(Ok(byte))
                    });
                    assert!(written > 0, "ring write must make progress");
                }
                let mut out = [0; 12];
                let mut copied = 0;
                while copied < out.len() {
                    let Poll::Ready(Ok(n)) =
                        uart_io::try_read(&mut reader, &errors, out.get_mut(copied..).checked()?, || {
                            black_box(());
                        })
                    else {
                        return Err("ring read must make progress".to_owned());
                    };
                    if n == 0 {
                        return Err("queued ring read returned zero bytes".to_owned());
                    }
                    copied = copied.strict_add(n);
                }
                Ok(black_box(out))
            });
        });
    });
}

/// Registers fresh eight-channel alarm engines over three prebuilt samples with Criterion `suite`.
///
/// # Panics
/// The engine must accept the demo rules and publish each update immediately.
fn alarm_policy(suite: &mut Criterion) {
    use dashboard_host_validation::alarms::{AlarmEngine, demo_contexts, demo_rules};
    let mut series = Series::new(Some(suite));
    let mut model = AcquisitionModel::demo();
    let snapshots = [0, 500, 1000].map(|at| {
        assert!(
            model.ingest_batch([1.0, 140.0, 120.0, 130.0, 70.0, 1100.0, 11.0, 1.3], at),
            "fresh fixture data"
        );
        model.snapshot()
    });
    let contexts = snapshots.map(|snapshot| demo_contexts(&snapshot));
    let rules = demo_rules();
    series.bench_function("alarms/eight_channel_three_samples", |bencher| {
        bencher.iter(|| {
            measured(|| {
                let mut engine = AlarmEngine::new(black_box(rules)).checked()?;
                for ((snapshot, context), at) in snapshots.iter().zip(&contexts).zip([0, 500, 1000]) {
                    let evaluated = black_box(engine.update(black_box(snapshot), black_box(context), at));
                    assert_eq!(evaluated, engine.snapshot(), "latest alert publication");
                }
                Ok(black_box(engine.snapshot()))
            });
        });
    });
}

/// Registers log insertion/snapshot and independently seeded plain/hinted page rendering with `suite`.
fn logging(suite: &mut Criterion) {
    use dashboard_config::ControlMap;
    use dashboard_host_validation::logging::{Level, LogStore};
    use dashboard_host_validation::logging_view::LogPage;
    let mut series = Series::new(Some(suite));
    let store = LogStore::<CriticalSectionRawMutex>::new();
    for n in 0..128 {
        store.push(Level::Info, n, format_args!("Transport observation {n}"));
    }
    series.bench_function("logging/insert_and_snapshot", |bencher| {
        bencher.iter(|| {
            let timestamp = black_box(1234);
            store.push(
                Level::Info,
                timestamp,
                format_args!("Transport observation {timestamp}"),
            );
            black_box(LogPage::capture(&store, None))
        });
    });
    // Selection/calibration of the insertion fixture cannot change pixel work.
    let render_store = LogStore::<CriticalSectionRawMutex>::new();
    for n in 0..128 {
        render_store.push(Level::Info, n, format_args!("Transport observation {n}"));
    }
    render_store.push(Level::Fault, 1234, format_args!("Transport fault"));
    let page = LogPage::capture(&render_store, None);
    let mut frame = AlignedFrame::boxed();
    series.bench_function("logging/full_page", |bencher| {
        bencher.iter(|| {
            page.draw_full(&mut St7789Renderer::new(&mut frame.0));
            black_box(&frame.0).as_ptr()
        });
    });
    let map = ControlMap::default();
    series.bench_function("logging/full_page_hinted", |bencher| {
        bencher.iter(|| {
            page.draw_full(&mut St7789Renderer::new(&mut frame.0));
            page.draw_hint(&mut St7789Renderer::new(&mut frame.0), black_box(&map));
            black_box(&frame.0).as_ptr()
        });
    });
}

/// Registers ordinary, unavailable and maximum-width Debug page fixture rendering with `suite`.
/// All displayed performance/clock values are synthetic inputs, not host or device measurements.
fn shared_debug(suite: &mut Criterion) {
    use dashboard_config::ControlMap;
    use dashboard_host_validation::backlight::Brightness;
    use dashboard_host_validation::debug_view::{DebugData, DebugPage};

    let map = ControlMap::default();
    let ordinary = DebugData {
        reset_cause: Some("POR"),
        source_status: Some("SYNTHETIC"),
        config_fault: Some(false),
        current_fps: Some(30.0),
        average_fps: Some(29.7),
        frame_count: Some(12_000),
        brightness: Some(Brightness::Full),
        settings_status: Some("SAVED"),
        buffer_swaps: Some(12_000),
        buffer_waits: Some(1),
        requested_cpu_hz: Some(280_000_000),
        configured_cpu_hz: Some(280_000_000),
        requested_spi_hz: Some(70_000_000),
        configured_spi_hz: Some(70_000_000),
        framebuffer_count: Some(2),
        framebuffer_bytes: Some(153_600),
        ..Default::default()
    };
    let maximal = DebugData {
        reset_cause: Some("LONG RESET CAUSE THAT MUST BE CLIPPED"),
        source_status: Some("LONG SOURCE STATUS THAT MUST BE CLIPPED"),
        config_fault: Some(true),
        config_fault_label: Some("LONG CONFIGURATION FAULT LABEL"),
        current_fps: Some(f32::MAX),
        average_fps: Some(f32::MAX),
        frame_count: Some(u32::MAX),
        brightness: Some(Brightness::Off),
        settings_status: Some("LONG SETTINGS STATUS"),
        buffer_swaps: Some(u32::MAX),
        buffer_waits: Some(u32::MAX),
        render_buffer_idx: Some(usize::MAX),
        flush_buffer_idx: Some(usize::MAX),
        core0_stack_used_kb: Some(u32::MAX),
        core0_stack_total_kb: Some(u32::MAX),
        core1_stack_used_kb: Some(u32::MAX),
        core1_stack_total_kb: Some(u32::MAX),
        static_ram_kb: Some(u32::MAX),
        ram_total_kb: Some(u32::MAX),
        cpu0_util_percent: Some(u32::MAX),
        cpu1_util_percent: Some(u32::MAX),
        frame_cycles: Some(u32::MAX),
        requested_cpu_hz: Some(u32::MAX),
        configured_cpu_hz: Some(u32::MAX),
        requested_spi_hz: Some(u32::MAX),
        configured_spi_hz: Some(u32::MAX),
        requested_voltage_mv: Some(u32::MAX),
        vreg_setting_mv: Some(u32::MAX),
        framebuffer_count: Some(u32::MAX),
        framebuffer_bytes: Some(u32::MAX),
        ..Default::default()
    };
    let cases = [
        ("ordinary", ordinary),
        ("unavailable", DebugData::default()),
        ("max_width", maximal),
    ];
    let mut frame = AlignedFrame::boxed();
    for entry in &cases {
        let (label, data) = (entry.0, &entry.1);
        Series::new(Some(suite)).bench_function(format!("debug/full_{label}"), |bencher| {
            bencher.iter(|| {
                DebugPage::new(black_box(data), black_box(&map)).draw(&mut St7789Renderer::new(&mut frame.0));
                black_box(&frame.0).as_ptr()
            });
        });
    }
}

/// Registers full settings-journal scan and rollover transaction models with `suite`; flash electrical effects are
/// absent.
///
/// # Panics
/// The journal must admit the seed records, load them and complete rollover successfully.
fn settings_journal(suite: &mut Criterion) {
    let mut run = || -> Result<(), String> {
        use dashboard_host_validation::settings::{self, PAGE_SIZE, SECTOR_SIZE, STORAGE_SIZE, Settings, Storage};

        /// Byte-addressed NOR model cloned outside timed rollover work.
        #[derive(Clone)]
        struct Memory(
            /// Two-sector settings storage; FF represents erased bits.
            [u8; STORAGE_SIZE],
        );
        impl Storage for Memory {
            /// Rejects inaccessible storage ranges.
            type Error = ();

            /// Copies from relative byte `offset` into `out` and returns Ok; an invalid range returns an error.
            fn read(
                &mut self,
                offset: u32,
                out: &mut [u8],
            ) -> Result<(), ()> {
                let at = usize::try_from(offset).map_err(|_out_of_range| ())?;
                out.copy_from_slice(self.0.get(at..at.checked_add(out.len()).ok_or(())?).ok_or(())?);
                Ok(())
            }

            /// AND-programs `page` at relative byte `offset` and returns Ok; invalid bounds return an error.
            /// This fixture does not validate alignment or reject attempted zero-to-one requests.
            fn program(
                &mut self,
                offset: u32,
                page: &[u8; PAGE_SIZE],
            ) -> Result<(), ()> {
                let at = usize::try_from(offset).map_err(|_out_of_range| ())?;
                let slice = self.0.get_mut(at..at.checked_add(PAGE_SIZE).ok_or(())?).ok_or(())?;
                for (byte, source) in slice.iter_mut().zip(page) {
                    *byte &= source;
                }
                Ok(())
            }

            /// Sets one sector from relative `offset` to FF and returns Ok; invalid bounds return an error.
            /// Alignment is supplied by the journal caller, not independently checked here.
            fn erase(
                &mut self,
                offset: u32,
            ) -> Result<(), ()> {
                let at = usize::try_from(offset).map_err(|_out_of_range| ())?;
                self.0
                    .get_mut(at..at.checked_add(SECTOR_SIZE).ok_or(())?)
                    .ok_or(())?
                    .fill(255);
                Ok(())
            }
        }
        let mut series = Series::new(Some(suite));
        let mut seeded = Memory([255; STORAGE_SIZE]);
        for n in 1..=16 {
            let written =
                settings::save(&mut seeded, Settings::new(n, 100, false, FpsMode::Off).checked()?).checked()?;
            assert_eq!(written.generation, u64::from(n), "journal seed");
        }
        let mut reader = seeded.clone();
        series.bench_function("settings/load_full_journal", |bencher| {
            bencher.iter(|| measured(|| Ok(black_box(settings::load(black_box(&mut reader)).checked()?))));
        });
        let desired = Settings::new(17, 100, true, FpsMode::Combined).checked()?;
        series.bench_function("settings/rollover_transaction_model", |bencher| {
            bencher.iter_batched(
                || seeded.clone(),
                |mut flash| {
                    batched(|| {
                        Ok(black_box(
                            settings::save(black_box(&mut flash), black_box(desired)).checked()?,
                        ))
                    })
                },
                criterion::BatchSize::PerIteration,
            );
        });
        drop(series);
        Ok(())
    };
    assert_eq!(run(), Ok(()), "settings_journal fixture");
}

/// Registers a complete park/write/resume/health-ticket model transaction with `suite` using fixed millisecond times.
/// Invalid acknowledgment/state transitions panic; no physical flash operation occurs.
///
/// # Panics
/// An invalid ticket, missing acknowledgment or rejected transition fails the transaction.
fn maintenance(suite: &mut Criterion) {
    use dashboard_host_validation::health::{Progress, ProgressMonitor};
    use dashboard_host_validation::maintenance::{Command, Gate, Owner};
    let mut series = Series::new(Some(suite));
    series.bench_function("settings/maintenance_transaction_model", |bencher| {
        bencher.iter(|| {
            measured(|| {
                let progress = black_box(Progress {
                    acquisition: 1,
                    rendering: 1,
                    input: 1,
                    completed: 0,
                    submitted: 0,
                    display_pending: false,
                });
                let mut health = ProgressMonitor::new(black_box(0), progress);
                let ticket = health.begin_maintenance(black_box(1), progress).checked()?;
                let mut gate = Gate::new();
                let request = gate.begin(black_box(&ticket)).checked()?;
                for owner in [Owner::Input, Owner::Acquisition] {
                    assert!(
                        black_box(gate.acknowledge(Command::Park(request), black_box(owner), true)),
                        "owner parked"
                    );
                }
                gate.begin_write(black_box(100)).checked()?;
                gate.writing(request, black_box(300)).checked()?;
                gate.release(request).checked()?;
                for owner in [Owner::Acquisition, Owner::Input] {
                    assert!(
                        black_box(gate.acknowledge(Command::Resume(request), black_box(owner), true)),
                        "owner resumed"
                    );
                }
                gate.finish(request, black_box(400)).checked()?;
                health.end_maintenance(ticket, black_box(401), progress).checked()?;
                Ok(black_box((health, gate)))
            });
        });
    });
}

criterion_group! {
    name = dashboard_perf;
    config = Criterion::default()
        .sample_size(30)
        .warm_up_time(Duration::from_secs(1))
        .measurement_time(Duration::from_secs(2));
    targets = framebuffer, widgets_and_history, acquisition, damage_planning, dashboard_scene, protocol, diagnostic_client, vehicle_session, vehicle_service, uart_ring, alarm_policy, logging, shared_debug, settings_journal, maintenance, input_mailbox, frame_window, target_kernels, mixed_scene_replay, coverage_suite, config_perf_suite, view_perf_suite, rule_perf_suite
}
criterion_main!(dashboard_perf);

/// Configuration codec/admission workloads.
#[path = "workloads/config_perf.rs"]
pub mod config_perf;
/// Shared exact-output benchmark prechecks and additional workloads.
#[path = "coverage/cases.rs"]
pub mod coverage;
/// Configured rule/LED/history workloads.
#[path = "workloads/rule_perf.rs"]
pub mod rule_perf;
/// Fixed changing-scene snapshots and paired replay loops.
#[path = "scene_replay/cases.rs"]
pub mod scene_replay;
/// Configured gauge, geometry and advanced presentation workloads.
#[path = "workloads/view_perf.rs"]
pub mod view_perf;

/// Registers verified eight-step prepared-raster and live-model replay pairs with `suite`, excluding setup.
fn mixed_scene_replay(suite: &mut Criterion) {
    let mut series = Series::new(Some(suite));
    scene_replay::verify();
    let snapshots = scene_replay::snapshots();
    let initial = scene_replay::model().snapshot();
    for retained in [false, true] {
        let mode = if retained { "retained" } else { "full" };
        series.bench_function(format!("scene/{mode}_all_changed_eight_frames"), |bencher| {
            bencher.iter_batched_ref(
                || scene_replay::Raster::new(&initial),
                |raster| raster.run(black_box(&snapshots), black_box(retained)),
                criterion::BatchSize::PerIteration,
            );
        });
        series.bench_function(format!("replay/demo_model_to_{mode}_eight_frames"), |bencher| {
            bencher.iter_batched_ref(
                || (scene_replay::model(), scene_replay::Raster::new(&initial)),
                |prepared| {
                    scene_replay::run_model(
                        black_box(&mut prepared.0),
                        black_box(&mut prepared.1),
                        black_box(retained),
                    )
                },
                criterion::BatchSize::PerIteration,
            );
        });
    }
    drop(series);
}

/// Registers the target's fixed eight-iteration kernels with `suite` after exact checksum preflight.
/// Setup and checksum stay outside timing; host timing remains distinct from target cycle measurements.
///
/// # Panics
/// Each kernel must produce its reviewed checksum before registration.
fn target_kernels(suite: &mut Criterion) {
    let mut run = || -> Result<(), String> {
        use dashboard_host_validation::display::FrameBuffer;
        use dashboard_host_validation::microbench::ITERATIONS;
        use dashboard_host_validation::microbench::workload::{Fixture, Kernel};

        for kind in Kernel::ALL {
            let name = format!("target_kernel/{kind:?}_eight_iterations");
            // Verify the same finite output before timing. Setup and full checksum
            // are excluded, matching the target batch's computation boundary.
            let mut check_frame = Box::new(FrameBuffer::new());
            let mut check_fixture = Fixture::new();
            for _ in 0..ITERATIONS {
                check_fixture.run(kind, &mut check_frame);
            }
            assert_eq!(
                check_fixture.checksum(kind, &check_frame).checked()?,
                kind.expected_checksum(),
                "finite retained workload checksum"
            );
            Series::new(Some(suite)).bench_function(&name, |bencher| {
                bencher.iter_batched_ref(
                    || (Box::new(FrameBuffer::new()), Fixture::new()),
                    |prepared| {
                        let (frame, fixture) = (&mut prepared.0, &mut prepared.1);
                        for _ in 0..ITERATIONS {
                            black_box(&mut *fixture).run(black_box(kind), black_box(frame));
                        }
                        let (pixels, state) = black_box((&*frame, &*fixture));
                        (pixels.as_ptr(), from_ref(state))
                    },
                    criterion::BatchSize::PerIteration,
                );
            });
        }
        Ok(())
    };
    assert_eq!(run(), Ok(()), "target_kernels fixture");
}

/// Frozen input behavior from 56af170, retained solely for paired host cost comparison.
#[path = "input_legacy/cases.rs"]
pub mod input_legacy;

/// Registers legacy/current event roundtrips with `suite` after checking identical single motion/press results.
///
/// # Panics
/// The frozen input checks and both mailbox round trips must agree.
fn input_mailbox(suite: &mut Criterion) {
    let mut series = Series::new(Some(suite));
    input_legacy::verify();
    let legacy = input_legacy::EncoderEvents::new();
    let current = EncoderEvents::new();
    legacy.publish_delta(5);
    legacy.publish_press();
    current.publish_delta(5);
    current.publish_press();
    assert_eq!(legacy.take(), (5_i32, 1), "legacy event coalescing");
    assert_eq!(current.take(), (5_i32, 1), "shared event coalescing");
    series.bench_function("input/legacy_atomic_roundtrip", |bencher| {
        bencher.iter(|| {
            legacy.publish_delta(black_box(5_i32));
            legacy.publish_press();
            black_box(legacy.take())
        });
    });
    series.bench_function("input/coherent_mailbox_roundtrip", |bencher| {
        bencher.iter(|| {
            current.publish_delta(black_box(5_i32));
            current.publish_press();
            black_box(current.take())
        });
    });
}

/// Registers one all-metric frame insertion and a 1500-frame window summary with `suite`; prepopulation is untimed.
///
/// # Panics
/// The window must accept every ordered frame and return a complete report.
fn frame_window(suite: &mut Criterion) {
    let mut run = || -> Result<(), String> {
        use dashboard_host_validation::display::pipeline::{BufferId, FrameToken};
        use dashboard_host_validation::display::telemetry::{FrameTrace, RenderTrace};
        use dashboard_host_validation::display::window::{FrameWindow, WINDOW_US};
        use dashboard_host_validation::input_trace::{InputCounters, InputTrace};
        let mut series = Series::new(Some(suite));
        let trace = |id, at: u64| {
            FrameTrace::finish(
                FrameToken {
                    buffer: BufferId::First,
                    sequence: id,
                },
                RenderTrace {
                    start_us: at,
                    end_us: at.strict_add(3),
                    queued_us: at.strict_add(5),
                    blocked_us: 2,
                    active_cycles: Some(50),
                    sample_us: Some(0),
                    input: Some(InputTrace {
                        first_id: id,
                        last_id: id,
                        observed_us: 0,
                        accepted_us: 1,
                        consumed_us: 2,
                        events: 1,
                    }),
                },
                at.strict_add(10),
                at.strict_add(20),
                153_600,
            )
            .checked()
        };
        let first = trace(1, 100)?;
        let second = trace(2, 115)?;
        series.bench_function("frame_window/record_all_metrics", |bencher| {
            bencher.iter_batched_ref(
                || {
                    batched(|| {
                        let mut w = Box::new(FrameWindow::new(0));
                        w.record(first).checked()?;
                        Ok(w)
                    })
                },
                |window| {
                    measured(|| {
                        black_box(window.as_mut().checked()?)
                            .record(black_box(second))
                            .checked()
                    });
                },
                criterion::BatchSize::PerIteration,
            );
        });
        series.bench_function("frame_window/summarize_1500_frames", |bencher| {
            bencher.iter_batched_ref(
                || {
                    batched(|| {
                        let mut w = Box::new(FrameWindow::new(0));
                        for id in 1_u64..=1500 {
                            w.record(trace(id, id.strict_mul(10_000))?).checked()?;
                        }
                        Ok(w)
                    })
                },
                |window| {
                    batched(|| {
                        Ok(black_box(
                            window
                                .as_mut()
                                .checked()?
                                .report(black_box(WINDOW_US), InputCounters::ZERO)
                                .checked()?
                                .checked()?,
                        ))
                    })
                },
                criterion::BatchSize::PerIteration,
            );
        });
        drop(series);
        Ok(())
    };
    assert_eq!(run(), Ok(()), "frame_window fixture");
}

/// Submit the complete `config_perf` catalogue to the live Criterion `suite`.
///
/// # Panics
/// Configuration preparation, round trips and rejection checks must all succeed.
fn config_perf_suite(suite: &mut Criterion) {
    assert_eq!(
        config_perf::benchmarks(&mut Series::new(Some(suite))),
        Ok(()),
        "registered config_perf"
    );
}

/// Submit the complete `rule_perf` catalogue to the live Criterion `suite`.
///
/// # Panics
/// All rules must qualify and the pager must cover each exactly once.
fn rule_perf_suite(suite: &mut Criterion) {
    assert_eq!(
        rule_perf::benchmarks(&mut Series::new(Some(suite))),
        Ok(()),
        "registered rule_perf"
    );
}

/// Submit the complete `view_perf` catalogue to the live Criterion `suite`.
///
/// # Panics
/// An invalid layout, omitted repaint or pixel mismatch fails the workload.
fn view_perf_suite(suite: &mut Criterion) {
    assert_eq!(
        view_perf::benchmarks(&mut Series::new(Some(suite))),
        Ok(()),
        "registered view_perf"
    );
}

/// Submit all verified synthetic cases to live Criterion `suite`.
fn coverage_suite(suite: &mut Criterion) { coverage::benchmarks(&mut Series::new(Some(suite)), &mut stderr()); }

/// Registers full and retained toggles in `series` from separate fresh caches. Only boost changes between
/// `scene` and `alternate`.
///
/// # Panics
/// The first retained render must initialize its independent framebuffer.
fn alternating(
    series: &mut Series<'_, Criterion>,
    scene: &DashboardScene<'_>,
    alternate: &DashboardSnapshot,
) {
    let snapshot = scene.measurements;
    for retained in [false, true] {
        // Independent initial pixels and cache: filtering or the preceding full
        // renderer must not leave the retained case with a mismatched cache.
        let mut alternating_frame = AlignedFrame::boxed();
        let mut alternating_cache = DashboardCache::new();
        assert!(
            alternating_cache
                .draw(&mut St7789Renderer::new(&mut alternating_frame.0), 0, scene)
                .clear,
            "initial render clears"
        );
        let label = if retained {
            "scene/retained_one_cell"
        } else {
            "scene/full_one_cell"
        };
        let mut toggle = false;
        series.bench_function(label, |bencher| {
            bencher.iter(|| {
                toggle = !toggle;
                let current_scene = DashboardScene {
                    readings: None,
                    layout: None,
                    measurements: if toggle { snapshot } else { alternate },
                    ..*scene
                };
                let changed = if retained {
                    alternating_cache
                        .draw(
                            &mut St7789Renderer::new(&mut alternating_frame.0),
                            0,
                            black_box(&current_scene),
                        )
                        .cells
                } else {
                    black_box(&current_scene).draw_full(&mut St7789Renderer::new(&mut alternating_frame.0));
                    u8::MAX
                };
                (changed, black_box(&alternating_frame.0).as_ptr())
            });
        });
    }
}
