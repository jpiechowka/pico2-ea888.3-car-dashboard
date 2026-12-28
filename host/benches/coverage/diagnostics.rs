//! Synthetic diagnostic terminal/replay workloads with exact quality, extrema and raster acceptance checks.
use core::hint::black_box;
use core::ops::ControlFlow::{self, Continue};

use criterion::{BatchSize, Criterion};
use dashboard_host_validation::acquisition::DashboardSnapshot;
use dashboard_host_validation::dashboard::{DashboardCache, DashboardScene};
use dashboard_host_validation::diagnostics::CanFrame;
use dashboard_host_validation::diagnostics::client::{Client, Event, Failure, Response};
use dashboard_host_validation::diagnostics::isotp::IsoError;
use dashboard_host_validation::diagnostics::longan::Rx12;
use dashboard_host_validation::diagnostics::request::Request;
use dashboard_host_validation::diagnostics::session::Session;
use dashboard_host_validation::display::{FrameBuffer, St7789Renderer};
use dashboard_host_validation::render::FpsMode;
use dashboard_host_validation::samples::{Quality, SensorId};
use dashboard_host_validation::vehicle_status::VehicleStatus;
use embedded_graphics::pixelcolor::Rgb565;
use embedded_graphics::prelude::RgbColor as _;

use crate::batch::batched;
use crate::registration::{Fixture as _, Series, compare, measured};

/// Returns an epoch-one PID05 client whose request completed transmission at 1 ms; reports failures at setup.
///
/// # Errors
/// Reports failure to construct the client or transmit its first request.
fn started() -> Result<Client, String> {
    let mut client = Client::new(0x7E0, 0x7E8, 1).checked()?;
    let tx = client.start(Request::Obd(5), 0).checked()?;
    compare(
        &(client.tx_completed(tx.token, 1).checked()?),
        &(Event::Ignored),
        "request transmitted",
    )?;
    Ok(client)
}

/// Terminal diagnostic scenario applied after the fixed request transmission.
#[derive(Clone, Copy, Debug)]
enum Terminal {
    /// Immediate NRC 0x12 response.
    Negative,
    /// Single-frame declared length exceeds actual payload.
    Malformed,
    /// No response before the configured response deadline.
    Timeout,
    /// NRC 0x78 extends waiting before terminal NRC 0x12.
    PendingThenNegative,
}
/// Fixed terminal cases registered with identical setup costs outside measured bodies.
const TERMINALS: [Terminal; 4] = [
    Terminal::Negative,
    Terminal::Malformed,
    Terminal::Timeout,
    Terminal::PendingThenNegative,
];
/// Initial pending-phase event followed by the terminal transport result.
struct TerminalPair(
    /// Event before a possible pending-response extension.
    ControlFlow<Response, Event>,
    /// Final event observed after the selected deadline or response.
    ControlFlow<Response, Event>,
);

/// Applies `case` to started `client` and returns optional pending-phase event plus terminal event.
/// Fixed fixture times are milliseconds; invalid frames or client state are reported.
///
/// # Errors
/// Reports a malformed frame or rejected protocol transition.
fn terminal(
    client: &mut Client,
    case: Terminal,
) -> Result<TerminalPair, String> {
    let frame = |bytes: &[u8]| CanFrame::new(0x7E8, bytes).checked();
    let initial = if matches!(case, Terminal::PendingThenNegative) {
        client
            .receive(&black_box(frame(&[3, 0x7F, 1, 0x78])?), 1, 400)
            .checked()?
    } else {
        Continue(Event::Ignored)
    };
    let result = match case {
        Terminal::Negative => client.receive(&black_box(frame(&[3, 0x7F, 1, 0x12])?), 1, 100),
        Terminal::Malformed => client.receive(&black_box(frame(&[7, 0x41, 5])?), 1, 100),
        Terminal::Timeout => client.tick(black_box(502)).map(Continue),
        Terminal::PendingThenNegative => client.receive(&black_box(frame(&[3, 0x7F, 1, 0x12])?), 1, 800),
    }
    .checked()?;
    Ok(TerminalPair(initial, result))
}

/// Asserts exact terminal categories, inactive final clients and ignored late responses for all four cases.
///
/// # Panics
/// An incorrect response category, pending state or late reply invalidates the case.
pub(crate) fn verify_terminals() {
    let run = || -> Result<(), String> {
        for case in TERMINALS {
            let mut client = started()?;
            let TerminalPair(initial, event) = terminal(&mut client, case)?;
            assert_eq!(
                initial,
                if matches!(case, Terminal::PendingThenNegative) {
                    Continue(Event::Pending)
                } else {
                    Continue(Event::Ignored)
                },
                "pending phase"
            );
            let expected = match case {
                Terminal::Negative | Terminal::PendingThenNegative => {
                    Event::Negative {
                        request: Request::Obd(5),
                        nrc: 0x12,
                    }
                }
                Terminal::Malformed => {
                    Event::Failed {
                        request: Request::Obd(5),
                        reason: Failure::Transport(IsoError::Length),
                    }
                }
                Terminal::Timeout => {
                    Event::Failed {
                        request: Request::Obd(5),
                        reason: Failure::ResponseTimeout,
                    }
                }
            };
            assert_eq!(event, Continue(expected), "{case:?}");
            assert!(!client.active(), "terminal request inactive");
            assert_eq!(
                client
                    .receive(&CanFrame::new(0x7E8, &[3, 0x41, 5, 135]).checked()?, 1, 900)
                    .checked()?,
                Continue(Event::Ignored),
                "late reply ignored"
            );
        }
        Ok(())
    };
    assert_eq!(run(), Ok(()), "verify_terminals fixture");
}

// Synthetic qualified RX12 records. Qualification is a fixture assumption;
// their contents do not establish DLC/flags or any real bridge/ECU support.
/// Synthetic RX12 capability response advertising only coolant PID05.
const CAP: [u8; 12] = [0, 0, 7, 0xE8, 6, 0x41, 0, 8, 0, 0, 0, 0];
/// Synthetic coolant response encoding 95 Celsius.
const COOLANT: [u8; 12] = [0, 0, 7, 0xE8, 3, 0x41, 5, 135, 0, 0, 0, 0];
/// Synthetic PID05 response with one extra declared payload byte, rejected by semantic length checks.
const BAD: [u8; 12] = [0, 0, 7, 0xE8, 4, 0x41, 5, 140, 0, 0, 0, 0];
/// Synthetic coolant response encoding 90 Celsius.
const LOW: [u8; 12] = [0, 0, 7, 0xE8, 3, 0x41, 5, 130, 0, 0, 0, 0];
/// Three contiguous replies; only the first 105-Celsius response is solicited and may update extrema.
const BURST: [u8; 36] = [
    0, 0, 7, 0xE8, 3, 0x41, 5, 145, 0, 0, 0, 0, 0, 0, 7, 0xE8, 3, 0x41, 5, 255, 0, 0, 0, 0, 0, 0, 7, 0xE8, 3, 0x41, 5,
    130, 0, 0, 0, 0,
];
/// One transport/presentation operation at a fixed replay time.
enum Action {
    /// Poll one millisecond earlier, then complete any returned transmission at the step time.
    Poll,
    /// Feed a raw RX12 fragment into the parser at the step time.
    Bytes(
        /// Borrowed fixed fixture fragment, possibly spanning multiple records.
        &'static [u8],
    ),
    /// Capture/render current state without polling or injecting samples.
    Observe,
}
/// Fixed operation and independently declared expected coolant state.
struct Step {
    /// Boot-relative operation/presentation time in milliseconds.
    at: u64,
    /// Transport operation performed before snapshot/raster observation.
    action: Action,
    /// Expected emitted OBD PID, or None for no transmission.
    request: Option<u8>,
    /// Expected coolant presentation quality at this time.
    quality: Quality,
    /// Expected available coolant Celsius value, or None when unqualified.
    value: Option<f32>,
    /// Last admitted coolant measurement time in milliseconds, retained through faults.
    sample_at: Option<u64>,
}
/// Returns seventeen fixed steps covering split frames, timeout, malformed payload, burst filtering and staleness.
fn steps() -> [Step; 17] {
    use Action::{Bytes, Observe, Poll};
    use Quality::{InvalidPayload, Stale, TransportError, Unknown, Valid};
    let step = |at, action, request, quality, value, sample_at| {
        Step {
            at,
            action,
            request,
            quality,
            value,
            sample_at,
        }
    };
    [
        step(1, Poll, Some(0), Unknown, None, None),
        step(200, Bytes(&CAP[..3]), None, Unknown, None, None),
        step(210, Bytes(&CAP[3..]), None, Unknown, None, None),
        step(231, Poll, Some(5), Unknown, None, None),
        step(600, Bytes(&COOLANT[..5]), None, Unknown, None, None),
        step(620, Bytes(&COOLANT[5..]), None, Valid, Some(95.0), Some(620)),
        step(1621, Poll, Some(5), Valid, Some(95.0), Some(620)),
        step(2123, Poll, None, TransportError, None, Some(620)),
        step(3123, Poll, Some(5), TransportError, None, Some(620)),
        step(3320, Bytes(&BAD), None, InvalidPayload, None, Some(620)),
        step(4321, Poll, Some(5), InvalidPayload, None, Some(620)),
        step(4600, Bytes(&BURST[..4]), None, InvalidPayload, None, Some(620)),
        step(4610, Bytes(&BURST[4..]), None, Valid, Some(105.0), Some(4610)),
        step(5611, Poll, Some(5), Valid, Some(105.0), Some(4610)),
        step(5710, Bytes(&LOW), None, Valid, Some(90.0), Some(5710)),
        step(6000, Observe, None, Valid, Some(90.0), Some(5710)),
        step(9001, Observe, None, Stale, None, Some(5710)),
    ]
}

/// Stateful synthetic UART-to-session-to-raster workload without real adapter I/O.
struct Replay {
    /// Sole diagnostic transaction/acquisition owner.
    session: Session<'static>,
    /// RX12 byte parser with a fixture-qualified initial boundary.
    parser: Rx12,
    /// Alternating landscape framebuffers.
    frames: [Box<FrameBuffer>; 2],
    /// Retained metadata for both framebuffers.
    cache: DashboardCache,
}
impl Replay {
    /// Returns a fresh parser/session sharing the confirmed initial epoch and two black buffers; reports invalid setup.
    ///
    /// # Errors
    /// The parser rejected its initial boundary or the session rejected the epoch.
    fn new() -> Result<Self, String> {
        let mut parser = Rx12::new();
        let epoch = parser.confirm_boundary().checked()?;
        Ok(Self {
            session: Session::new(0x7E8, epoch).checked()?,
            parser,
            frames: [Box::new(FrameBuffer::new()), Box::new(FrameBuffer::new())],
            cache: DashboardCache::new(),
        })
    }

    /// Applies `step` and returns its emitted PID if polling starts a request; byte/observe steps return None.
    /// Mutates parser/session and acknowledges TX immediately at step time; invalid transitions return errors.
    ///
    /// # Errors
    /// Reports failure to poll or decode a frame before the requested replay observation.
    fn advance(
        &mut self,
        step: &Step,
    ) -> Result<Option<u8>, String> {
        Ok(match step.action {
            Action::Poll => {
                self.session
                    .poll(black_box(step.at.strict_sub(1)))
                    .checked()?
                    .map(|tx| {
                        compare(
                            &(self.session.tx_completed(tx.token, black_box(step.at))),
                            &(Ok(None)),
                            "immediate request TX",
                        )?;
                        tx.frame.data().get(2).copied().checked()
                    })
                    .transpose()?
            }
            Action::Bytes(bytes) => {
                for &byte in black_box(bytes) {
                    if let Some(record) = self.parser.push(byte).checked()? {
                        let frame = CanFrame::new(record.id(), record.data()).checked()?;
                        compare(
                            &(black_box(self.session.receive(&frame, record.epoch(), black_box(step.at)))),
                            &(Ok(None)),
                            "single frame exchange",
                        )?;
                    }
                }
                None
            }
            Action::Observe => None,
        })
    }

    /// Draws `snapshot` at `now` ms into buffer `index` modulo two; `retained` chooses cache versus complete paint.
    /// Derives vehicle quality/status from that same snapshot without injecting measurements. Returns the repainted
    /// cell mask.
    fn draw(
        &mut self,
        snapshot: &DashboardSnapshot,
        index: usize,
        now: u64,
        retained: bool,
    ) -> u8 {
        let scene = DashboardScene {
            readings: None,
            layout: None,
            measurements: black_box(snapshot),
            status: VehicleStatus::derive(false, None, snapshot, now),
            now_ms: now,
            blink_on: false,
            boost_psi: false,
            fps_mode: FpsMode::Off,
            fps_instant: 0.0,
            fps_average: 0.0,
            backgrounds: [Rgb565::BLACK; 8],
            overlay: None,
        };
        let frame = if index & 1 == 0 {
            &mut self.frames[0]
        } else {
            &mut self.frames[1]
        };
        let mut display = St7789Renderer::new(frame);
        let cells = if retained {
            black_box(self.cache.draw(&mut display, index & 1, black_box(&scene))).cells
        } else {
            black_box(&scene).draw_full(&mut display);
            u8::MAX
        };
        black_box((&*frame, cells)).1
    }

    /// Returns success when ordered `steps` issue the expected PIDs and collectively repaint all cells.
    /// `retained` selects cached drawing for each snapshot.
    ///
    /// # Errors
    /// An invalid step interrupts the replay before the final framebuffer assertion.
    fn run(
        &mut self,
        steps: &[Step],
        retained: bool,
    ) -> Result<(), String> {
        let mut touched = 0;
        for (i, step) in steps.iter().enumerate() {
            compare(
                &(black_box(self.advance(black_box(step))?)),
                &(step.request),
                "scheduled PID",
            )?;
            touched |= self.draw(&self.session.snapshot(), i, step.at, retained);
        }
        compare(&(touched), &(u8::MAX), "initial frames cover every cell")?;
        Ok(())
    }
}

/// Asserts every replay PID, quality/value/age, both framebuffer contents, extrema and terminal counters.
///
/// # Panics
/// Any mismatch in timestamps, quality, terminal counts, or replayed pixels fails the fixture.
pub(crate) fn verify_replay() {
    let run = || -> Result<(), String> {
        let steps = steps();
        let mut retained = Replay::new()?;
        let mut full = Replay::new()?;
        for (i, step) in steps.iter().enumerate() {
            assert_eq!(retained.advance(step)?, step.request, "request at {}", step.at);
            assert_eq!(full.advance(step)?, step.request, "expected request sequence");
            let snapshot = retained.session.snapshot();
            assert_eq!(snapshot, full.session.snapshot(), "full and retained sessions agree");
            assert_eq!(
                snapshot.quality(SensorId::Water, step.at),
                step.quality,
                "quality at {}",
                step.at
            );
            assert_eq!(
                snapshot.value_at(SensorId::Water, step.at),
                step.value,
                "coolant reading"
            );
            assert_eq!(
                snapshot.sensor(SensorId::Water).sampled_at_ms(),
                step.sample_at,
                "last sample time"
            );
            assert_eq!(
                snapshot.metadata()[2]
                    .received_at_ms
                    .map(|sample_time| step.at.strict_sub(sample_time)),
                step.sample_at.map(|sample_time| step.at.strict_sub(sample_time)),
                "coolant age"
            );
            let repainted = retained.draw(&snapshot, i, step.at, true);
            if i < 2 {
                assert_eq!(repainted, u8::MAX, "cold buffer");
            }
            assert_eq!(full.draw(&snapshot, i, step.at, false), u8::MAX, "complete reference");
            assert!(retained.frames == full.frames, "image at {}", step.at);
        }
        let snapshot = retained.session.snapshot();
        assert_eq!(
            snapshot.sensor(SensorId::Water).minimum(),
            Some(90.0),
            "lowest qualified coolant"
        );
        assert_eq!(
            snapshot.sensor(SensorId::Water).maximum(),
            Some(105.0),
            "unsolicited burst replies cannot alter peaks"
        );
        let counters = retained.session.counters();
        assert_eq!(counters.completed, 4, "completed requests");
        assert_eq!(counters.timeouts, 1, "timeout count");
        assert_eq!(counters.malformed, 1, "malformed frame count");
        assert!(retained.parser.at_boundary(), "record boundary");
        for mode in [false, true] {
            let mut actual = Replay::new()?;
            actual.run(&steps, mode)?;
            assert_eq!(actual.frames, full.frames, "full and retained pixels agree");
            assert_eq!(
                actual.session.snapshot(),
                snapshot,
                "measured session matches verified replay"
            );
        }
        Ok(())
    };
    assert_eq!(run(), Ok(()), "verify_replay fixture");
}

/// Registers verified terminal and seventeen-frame replay workloads with Criterion `suite`, excluding fresh setup from
/// timing.
pub(super) fn benchmarks(suite: &mut Series<'_, Criterion>) {
    verify_terminals();
    verify_replay();
    for case in TERMINALS {
        suite.bench_function(format!("client_terminal/{case:?}"), |bencher| {
            bencher.iter_batched_ref(
                || batched(started),
                |client| {
                    batched(|| {
                        Ok(black_box(terminal(
                            black_box(client.as_mut().checked()?),
                            black_box(case),
                        )?))
                    })
                },
                BatchSize::PerIteration,
            );
        });
    }
    let steps = steps();
    for retained in [false, true] {
        let mode = if retained { "retained" } else { "full" };
        suite.bench_function(
            format!("replay/slow_bursty_session_to_{mode}_seventeen_frames"),
            |bencher| {
                bencher.iter_batched_ref(
                    || batched(Replay::new),
                    |replay| measured(|| replay.as_mut().checked()?.run(black_box(&steps), black_box(retained))),
                    BatchSize::PerIteration,
                );
            },
        );
    }
}
