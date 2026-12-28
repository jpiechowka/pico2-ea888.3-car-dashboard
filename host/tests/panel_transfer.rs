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
//! Software panel transaction model for exact payload reconstruction and fault-boundary ownership.

/// Shared assertions and checked extraction retain the caller and observed error.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;

#[cfg(test)]
mod tests {
    //! Check the panel transaction, selection lifetime or final pixels against the recorded scenarios.
    use core::cell::Cell;
    use core::future::poll_fn;
    use core::pin::pin;
    use core::sync::atomic::{AtomicBool, Ordering};
    use core::task::{Context, Poll, Waker};
    use std::sync::Mutex;

    use dashboard_config::{Geometry, Orientation};
    use dashboard_host_validation::display::damage::DamagePlan;
    use dashboard_host_validation::display::transfer::{
        FlushError,
        PanelBus,
        PanelState,
        flush_oriented_plan,
        flush_plan,
    };
    use dashboard_host_validation::display::{FrameBuffer, WIDTH};

    use super::checks::{Checked as _, check, check_eq};

    /// Immediate panel-bus model; exercises protocol ordering without simulating electrical scanout.
    struct ModelBus {
        /// Reconstructed RGB565 panel memory in current logical geometry.
        panel: Box<FrameBuffer>,
        /// Geometry selected by the latest accepted MADCTL byte.
        geometry: Geometry,
        /// Inclusive column window.
        columns: [usize; 2],
        /// Inclusive row window.
        rows: [usize; 2],
        /// Next logical pixel coordinate inside the active RAMWR window.
        cursor: [usize; 2],
        /// Successfully accepted command bytes and copied parameter payloads.
        commands: Vec<(u8, Vec<u8>)>,
        /// Whether pixel selection remains asserted.
        active: bool,
        /// Number of attempted command/parameter/start/payload boundaries.
        operations: usize,
        /// Zero-based boundary at which to inject failure; None disables injection.
        fail_at: Option<usize>,
        /// Pixel bytes successfully copied into panel memory.
        payload_bytes: usize,
    }
    impl ModelBus {
        /// Returns a zeroed landscape panel with optional zero-based failure boundary `fail_at`.
        fn new(fail_at: Option<usize>) -> Self {
            Self {
                panel: Box::default(),
                geometry: Geometry::Landscape,
                columns: [0; 2],
                rows: [0; 2],
                cursor: [0; 2],
                commands: Vec::new(),
                active: false,
                operations: 0,
                fail_at,
                payload_bytes: 0,
            }
        }

        /// Record one attempted bus boundary, returning its admission outcome.
        ///
        /// # Errors
        /// Returns the injected failure at the configured index or a counter overflow.
        fn operation(&mut self) -> Result<(), &'static str> {
            let failed = self.fail_at == Some(self.operations);
            self.operations = self.operations.checked_add(1).ok_or("boundary overflow")?;
            if failed { Err(INJECTED) } else { Ok(()) }
        }

        /// Apply one `command` and its `parameters` after both simulated writes succeed.
        ///
        /// # Errors
        /// Returns a boundary failure or malformed selection, orientation or window.
        fn record_command(
            &mut self,
            command: u8,
            parameters: &[u8],
        ) -> Result<(), &'static str> {
            if self.active {
                return Err("command during pixel selection");
            }
            self.operation()?;
            self.operation()?;
            if command == 0x36 {
                self.geometry = match *parameters {
                    [0x60 | 0xA0] => Geometry::Landscape,
                    [0x00 | 0xC0] => Geometry::Portrait,
                    _ => return Err("invalid MADCTL"),
                };
            } else {
                let &[a0, a1, b0, b1] = parameters else {
                    return Err("invalid address length");
                };
                let bounds = [
                    usize::from(u16::from_be_bytes([a0, a1])),
                    usize::from(u16::from_be_bytes([b0, b1])),
                ];
                if bounds[0] > bounds[1] {
                    return Err("reversed window");
                }
                match command {
                    0x2A => self.columns = bounds,
                    0x2B => self.rows = bounds,
                    _ => return Err("unexpected command"),
                }
            }
            self.commands.push((command, parameters.to_vec()));
            Ok(())
        }

        /// Copy complete RGB565 `bytes` into the selected window and advance the cursor.
        ///
        /// # Errors
        /// Returns an odd length, invalid window or accounting overflow. Prior pixels remain visible.
        fn copy_pixels(
            &mut self,
            bytes: &[u8],
        ) -> Result<(), &'static str> {
            let (words, remainder) = bytes.as_chunks::<2>();
            if !remainder.is_empty() {
                return Err("odd byte length");
            }
            let width = usize::from(self.geometry.width());
            let height = usize::from(self.geometry.height());
            for word in words {
                let [x, y] = self.cursor;
                if x > self.columns[1] || y > self.rows[1] || x >= width || y >= height {
                    return Err("pixel outside window");
                }
                let at = y
                    .checked_mul(width)
                    .and_then(|row| row.checked_add(x))
                    .ok_or("pixel index overflow")?;
                self.panel
                    .as_chunks_mut::<2>()
                    .0
                    .get_mut(at)
                    .ok_or("outside framebuffer")?
                    .copy_from_slice(word);
                self.cursor = if x == self.columns[1] {
                    [self.columns[0], y.checked_add(1).ok_or("row overflow")?]
                } else {
                    [x.checked_add(1).ok_or("column overflow")?, y]
                };
            }
            self.payload_bytes = self
                .payload_bytes
                .checked_add(bytes.len())
                .ok_or("payload byte overflow")?;
            Ok(())
        }
    }

    /// Keep injected failures distinct from rejected model invariants.
    const INJECTED: &str = "injected boundary failure";

    impl PanelBus for ModelBus {
        /// Boundary failure or violated panel protocol invariant.
        type Error = &'static str;

        /// Return a future accepting `command` and `parameters` only on its first poll.
        fn command(
            &mut self,
            command: u8,
            parameters: &[u8],
        ) -> impl Future<Output = Result<(), Self::Error>> {
            poll_fn(move |_| Poll::Ready(self.record_command(command, parameters)))
        }

        /// Return a future selecting RAMWR on its first poll after a successful boundary.
        fn begin_pixels(&mut self) -> impl Future<Output = Result<(), Self::Error>> {
            poll_fn(move |_| {
                if self.active {
                    return Poll::Ready(Err("selection already active"));
                }
                self.operation()?;
                self.active = true;
                self.cursor = [self.columns[0], self.rows[0]];
                self.commands.push((0x2C, Vec::new()));
                Poll::Ready(Ok(()))
            })
        }

        /// Return a future notifying `on_started` once after the first boundary attempt for `bytes`.
        /// A failed boundary performs no copy. The caller still releases selection.
        fn pixels<F>(
            &mut self,
            bytes: &[u8],
            on_started: Option<F>,
        ) -> impl Future<Output = Result<(), Self::Error>>
        where
            F: FnOnce(),
        {
            let mut start = on_started;
            poll_fn(move |_| {
                if !self.active {
                    return Poll::Ready(Err("unselected payload"));
                }
                let result = self.operation();
                if let Some(notify) = start.take() {
                    notify();
                }
                result?;
                Poll::Ready(self.copy_pixels(bytes))
            })
        }

        /// Deassert the current pixel selection.
        ///
        /// # Panics
        /// Fails if no transfer was active.
        fn end_pixels(&mut self) {
            assert!(self.active, "release without selection");
            self.active = false;
        }
    }

    /// Poll immediate `future` once and return the completed output.
    ///
    /// # Errors
    /// Returns an error if the immediate model suspends.
    fn run<T>(future: impl Future<Output = T>) -> Result<T, String> {
        let mut pending = pin!(future);
        match pending.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(result) => Ok(result),
            Poll::Pending => Err("model bus unexpectedly pending".into()),
        }
    }

    /// Return a black landscape frame with two A55A pixels including the bottom-right corner.
    ///
    /// # Errors
    /// Returns an arithmetic or frame bounds error for either fixture coordinate.
    fn changed_frame() -> Result<Box<FrameBuffer>, String> {
        let mut frame = Box::<FrameBuffer>::default();
        for (x, y) in [(17_usize, 29_usize), (319, 239)] {
            let at = y.checked_mul(WIDTH).checked()?.checked_add(x).checked()?;
            *frame.as_chunks_mut::<2>().0.get_mut(at).checked()? = [0xA5, 0x5A];
        }
        Ok(frame)
    }

    /// Partial/full plans reconstruct identical pixels with one start callback; empty plans perform no I/O.
    ///
    /// # Errors
    /// Returns a pending transfer, wrong command or byte count, selection leak or pixel mismatch.
    #[test]
    fn shared_transaction_path_reconstructs_partial_full_and_empty_updates() -> Result<(), String> {
        let frame = changed_frame()?;
        for plan in [DamagePlan::between(&FrameBuffer::new(), &frame), DamagePlan::full()] {
            let mut bus = ModelBus::new(None);
            let started = Cell::new(0_i32);
            run(flush_plan(&mut bus, &frame, &plan, || {
                started.set(started.get() + 1_i32);
            }))?
            .checked()?;
            check!(bus.panel == frame);
            check!(!bus.active);
            check_eq!(started.get(), 1_i32);
            check_eq!(bus.payload_bytes, plan.bytes());
            for commands in bus.commands.as_chunks::<3>().0 {
                check_eq!(
                    commands.iter().map(|command| command.0).collect::<Vec<_>>(),
                    vec![0x2A, 0x2B, 0x2C]
                );
            }
        }
        let mut bus = ModelBus::new(None);
        let empty = DamagePlan::between(&frame, &frame);
        let unexpected = Cell::new(false);
        run(flush_plan(&mut bus, &frame, &empty, || unexpected.set(true)))?.checked()?;
        check!(!unexpected.get(), "empty payload started");
        check_eq!(bus.operations, 0);
        Ok(())
    }

    /// Every injected command or row failure stops further writes and leaves selection deasserted.
    ///
    /// # Errors
    /// Returns an unexpected boundary error, later write, duplicate callback or asserted selection.
    #[test]
    fn every_command_and_row_failure_stops_writes_and_deasserts_selection() -> Result<(), String> {
        let frame = changed_frame()?;
        let plan = DamagePlan::between(&FrameBuffer::new(), &frame);
        let mut success = ModelBus::new(None);
        run(flush_plan(&mut success, &frame, &plan, || {}))?.checked()?;
        for fail_at in 0..success.operations {
            let mut bus = ModelBus::new(Some(fail_at));
            let started = Cell::new(0_i32);
            check_eq!(
                run(flush_plan(&mut bus, &frame, &plan, || {
                    started.set(started.get() + 1_i32);
                }))?,
                Err(INJECTED)
            );
            check!(!bus.active, "operation {fail_at}");
            check_eq!(bus.operations, fail_at + 1);
            check!(started.get() <= 1_i32);
        }
        Ok(())
    }

    /// Each orientation change writes MADCTL before a full window/payload, even when all pixels are black.
    ///
    /// # Errors
    /// Returns a missing orientation command, incomplete rewrite or incorrect completion identity.
    #[test]
    fn black_rotation_writes_madctl_then_complete_window_and_payload() -> Result<(), String> {
        let frame = Box::<FrameBuffer>::default();
        let mut bus = ModelBus::new(None);
        let mut state = PanelState::initialized(Orientation::Landscape);
        for (orientation, madctl) in [
            (Orientation::Portrait, 0x00),
            (Orientation::LandscapeInverted, 0xA0),
            (Orientation::PortraitInverted, 0xC0),
            (Orientation::Landscape, 0x60),
        ] {
            let before = bus.commands.len();
            let bytes_before = bus.payload_bytes;
            let plan = DamagePlan::full_in(orientation.geometry());
            let started = Cell::new(0_i32);
            run(flush_oriented_plan(
                &mut bus,
                &mut state,
                &frame,
                &plan,
                orientation,
                || started.set(started.get() + 1_i32),
            ))?
            .checked()?;
            check_eq!(started.get(), 1_i32);
            check_eq!(bus.payload_bytes - bytes_before, 153_600);
            check_eq!(
                bus.commands
                    .get(before..)
                    .checked()?
                    .iter()
                    .map(|command| command.0)
                    .collect::<Vec<_>>(),
                vec![0x36, 0x2A, 0x2B, 0x2C]
            );
            check_eq!(bus.commands.get(before).checked()?.1, vec![madctl]);
            check_eq!(bus.columns, [0, usize::from(orientation.geometry().width()) - 1]);
            check_eq!(bus.rows, [0, usize::from(orientation.geometry().height()) - 1]);
            check_eq!(state.programmed_orientation(), Some(orientation));
            check_eq!(state.completed_orientation(), Some(orientation));
        }
        Ok(())
    }

    /// Orientation changes reject empty, partial or mismatched geometry plans without any bus operation.
    ///
    /// # Errors
    /// Returns an inadmissible start, accepted mismatched plan or unexpected bus operation.
    #[test]
    fn orientation_checked_seam_rejects_empty_partial_and_wrong_geometry_without_io() -> Result<(), String> {
        let frame = Box::<FrameBuffer>::default();
        let mut changed = Box::<FrameBuffer>::default();
        *changed.get_mut(153_599).checked()? = 1;
        for plan in [
            DamagePlan::between_in(Geometry::Portrait, &frame, &frame),
            DamagePlan::between_in(Geometry::Portrait, &frame, &changed),
            DamagePlan::full(),
        ] {
            let mut bus = ModelBus::new(None);
            let mut state = PanelState::initialized(Orientation::Landscape);
            let unexpected = Cell::new(false);
            check!(
                run(flush_oriented_plan(
                    &mut bus,
                    &mut state,
                    &frame,
                    &plan,
                    Orientation::Portrait,
                    || unexpected.set(true)
                ))?
                .is_err()
            );
            check!(!unexpected.get(), "invalid start");
            check_eq!(bus.operations, 0);
            check_eq!(state.programmed_orientation(), Some(Orientation::Landscape));
        }
        Ok(())
    }

    /// Every rotation fault invalidates completed content; uncertain MADCTL and payload state require full rewrite.
    ///
    /// # Errors
    /// Returns unexpected orientation state, payload start or write after an injected fault.
    #[test]
    fn each_rotation_fault_invalidates_completed_content_and_requires_full_rewrite() -> Result<(), String> {
        let frame = Box::<FrameBuffer>::default();
        let plan = DamagePlan::full_in(Geometry::Portrait);
        for fail_at in 0..8 {
            let mut bus = ModelBus::new(Some(fail_at));
            let mut state = PanelState::initialized(Orientation::Landscape);
            let starts = Cell::new(0);
            check_eq!(
                run(flush_oriented_plan(
                    &mut bus,
                    &mut state,
                    &frame,
                    &plan,
                    Orientation::Portrait,
                    || starts.set(starts.get() + 1)
                ))?,
                Err(FlushError::Bus(INJECTED))
            );
            check_eq!(state.completed_orientation(), None);
            check_eq!(
                state.programmed_orientation(),
                if fail_at < 2 { None } else { Some(Orientation::Portrait) }
            );
            check_eq!(starts.get(), usize::from(fail_at == 7));
            check!(!bus.active);
            let empty = DamagePlan::between_in(Geometry::Portrait, &frame, &frame);
            let operations = bus.operations;
            check_eq!(
                run(flush_oriented_plan(
                    &mut bus,
                    &mut state,
                    &frame,
                    &empty,
                    Orientation::Portrait,
                    || {}
                ))?,
                Err(FlushError::FullRewriteRequired)
            );
            check_eq!(bus.operations, operations);
        }
        Ok(())
    }

    /// A matching completed portrait base permits a 512-byte partial update without another MADCTL write.
    ///
    /// # Errors
    /// Returns an unexpected rotation command, payload length or reconstructed portrait pixel.
    #[test]
    fn same_orientation_retains_partial_damage_without_madctl() -> Result<(), String> {
        let previous = Box::<FrameBuffer>::default();
        let mut frame = Box::<FrameBuffer>::default();
        *frame.get_mut(153_599).checked()? = 0x9A;
        let mut bus = ModelBus::new(None);
        let mut state = PanelState::initialized(Orientation::Landscape);
        run(flush_oriented_plan(
            &mut bus,
            &mut state,
            &previous,
            &DamagePlan::full_in(Geometry::Portrait),
            Orientation::Portrait,
            || {},
        ))?
        .checked()?;
        bus.commands.clear();
        let bytes_before = bus.payload_bytes;
        let plan = DamagePlan::between_in(Geometry::Portrait, &previous, &frame);
        run(flush_oriented_plan(
            &mut bus,
            &mut state,
            &frame,
            &plan,
            Orientation::Portrait,
            || {},
        ))?
        .checked()?;
        check!(bus.panel == frame);
        check_eq!(bus.payload_bytes - bytes_before, 512);
        check_eq!(
            bus.commands.iter().map(|command| command.0).collect::<Vec<_>>(),
            vec![0x2A, 0x2B, 0x2C]
        );
        Ok(())
    }

    /// A delayed prior payload retains transfer ownership until return, before the next orientation command.
    ///
    /// # Errors
    /// Returns a poisoned trace, missing callback or orientation change before payload return.
    #[test]
    fn next_orientation_command_waits_for_previous_payload_return() -> Result<(), String> {
        let ready = AtomicBool::new(false);
        let events = Mutex::new(Vec::new());
        let starts = Cell::new(0_i32);
        let frame = Box::<FrameBuffer>::default();
        let mut bus = DelayedBus {
            bus: ModelBus::new(None),
            ready: &ready,
            events: &events,
        };
        let mut state = PanelState::initialized(Orientation::Landscape);
        let sequence = async {
            flush_oriented_plan(
                &mut bus,
                &mut state,
                &frame,
                &DamagePlan::full(),
                Orientation::Landscape,
                || starts.set(starts.get() + 1_i32),
            )
            .await
            .checked()?;
            flush_oriented_plan(
                &mut bus,
                &mut state,
                &frame,
                &DamagePlan::full_in(Geometry::Portrait),
                Orientation::Portrait,
                || starts.set(starts.get() + 1_i32),
            )
            .await
            .checked()?;
            Ok::<(), String>(())
        };
        let mut pending = pin!(sequence);
        let mut cx = Context::from_waker(Waker::noop());
        check_eq!(pending.as_mut().poll(&mut cx), Poll::Pending);
        check_eq!(starts.get(), 1_i32);
        check!(!events.lock().checked()?.contains(&"madctl"));
        ready.store(true, Ordering::Release);
        check_eq!(pending.as_mut().poll(&mut cx), Poll::Ready(Ok(())));
        check_eq!(starts.get(), 2_i32);
        let observed = events.lock().checked()?.clone();
        check!(
            observed.iter().position(|event| *event == "payload_return").checked()?
                < observed.iter().position(|event| *event == "madctl").checked()?
        );
        Ok(())
    }

    /// Capacity failure leaves the command prefix intact and no pixel half-written.
    ///
    /// # Errors
    /// Returns a payload start, selection release or partial recording mismatch.
    #[test]
    fn wire_capture_retains_only_complete_operations() -> Result<(), String> {
        use dashboard_host_validation::display::transfer::{WireCapture, WireError};
        let frame = Box::<FrameBuffer>::default();
        let mut storage = [0xA5; 12];
        let mut bus = WireCapture::new(&mut storage);
        let started = Cell::new(false);
        check_eq!(
            run(flush_plan(&mut bus, &frame, &DamagePlan::full(), || started.set(true)))?,
            Err(WireError::Capacity),
            "only room for commands and half a pixel"
        );
        check!(started.get(), "the payload future was polled");
        check!(!bus.selected(), "failed payload must release selection");
        check_eq!(
            bus.bytes(),
            [0x2A, 0, 0, 1, 0x3F, 0x2B, 0, 0, 0, 0xEF, 0x2C],
            "landscape window"
        );
        check_eq!(storage.last(), Some(&0xA5), "spare byte untouched");
        Ok(())
    }

    /// An offline region write must contain complete pixels and respect chip selection.
    ///
    /// # Errors
    /// Returns a command ordering, selection, byte capacity or payload framing mismatch.
    #[test]
    fn wire_capture_rejects_bad_sequences_and_partial_pixels() -> Result<(), String> {
        use dashboard_host_validation::display::transfer::{WireCapture, WireError};
        let mut storage = [0; 3];
        let mut bus = WireCapture::new(&mut storage);
        check_eq!(
            run(bus.pixels(&[1, 2], None::<fn()>))?,
            Err(WireError::Sequence),
            "no RAMWR"
        );
        check_eq!(run(bus.begin_pixels())?, Ok(()), "RAMWR");
        check_eq!(
            run(bus.command(0x36, &[0]))?,
            Err(WireError::Sequence),
            "cannot switch modes mid-transfer"
        );
        check_eq!(run(bus.begin_pixels())?, Err(WireError::Sequence), "already selected");
        for invalid in [[].as_slice(), [1].as_slice()] {
            check_eq!(
                run(bus.pixels(invalid, None::<fn()>))?,
                Err(WireError::Payload),
                "whole pixels only"
            );
        }
        check_eq!(
            run(bus.pixels(&[0xAA, 0x55], None::<fn()>))?,
            Ok(()),
            "last complete pixel fits"
        );
        bus.end_pixels();
        check_eq!(bus.bytes(), [0x2C, 0xAA, 0x55], "no partial effects");
        Ok(())
    }

    /// Dropping an unpolled write must have no observable effect on the recorder.
    ///
    /// # Errors
    /// Returns unexpected traffic, a callback or a selection change before the first poll.
    #[test]
    fn unpolled_writes_are_inert_in_offline_replay() -> Result<(), String> {
        use dashboard_host_validation::display::transfer::WireCapture;

        let mut storage = [0; 8];
        let mut bus = WireCapture::new(&mut storage);
        let observed = Cell::new(false);
        {
            let _unpolled = bus.command(0x36, &[0x60]);
        }
        check!(bus.bytes().is_empty(), "command has not started");
        check_eq!(run(bus.begin_pixels())?, Ok(()), "RAMWR");
        {
            let _unpolled = bus.pixels(&[0xAA, 0x55], Some(|| observed.set(true)));
        }
        check!(!observed.get(), "payload has not started");
        check!(bus.selected(), "RAMWR remains active");
        bus.end_pixels();
        check_eq!(bus.bytes(), [0x2C], "only RAMWR");
        Ok(())
    }
    use dashboard_host_validation::display::pipeline::after_first_poll;
    /// Model bus whose payload future is manually released by the test.
    struct DelayedBus<'gate> {
        /// Immediate reconstruction and boundary-failure model.
        bus: ModelBus,
        /// Shared readiness gate; false leaves payload pending without copying.
        ready: &'gate AtomicBool,
        /// Ordered poll/command/return observations.
        events: &'gate Mutex<Vec<&'static str>>,
    }
    impl PanelBus for DelayedBus<'_> {
        /// Forwarded panel operation or poisoned event recording failure.
        type Error = String;

        /// Logs attempted `command`, forwards `parameters`, and returns the model's validation/failure result.
        async fn command(
            &mut self,
            command: u8,
            parameters: &[u8],
        ) -> Result<(), Self::Error> {
            self.events
                .lock()
                .checked()?
                .push(if command == 0x36 { "madctl" } else { "window" });
            self.bus.command(command, parameters).await.checked()
        }

        /// Returns the model's selection result, rejecting an already-selected transfer.
        async fn begin_pixels(&mut self) -> Result<(), Self::Error> { self.bus.begin_pixels().await.checked() }

        /// Waits for readiness before copying `bytes`; invokes optional `on_started` after the first poll.
        /// Returns the model copy result and records successful return. Dropping while pending copies no bytes.
        async fn pixels<F>(
            &mut self,
            bytes: &[u8],
            on_started: Option<F>,
        ) -> Result<(), Self::Error>
        where
            F: FnOnce(),
        {
            after_first_poll(
                poll_fn(|_| {
                    self.events.lock().checked()?.push("payload_poll");
                    if self.ready.load(Ordering::Acquire) {
                        Poll::Ready(Ok::<(), Self::Error>(()))
                    } else {
                        Poll::Pending
                    }
                }),
                || {
                    if let Some(callback) = on_started {
                        callback();
                    }
                },
            )
            .await?;
            self.bus.pixels(bytes, None::<fn()>).await.checked()?;
            self.events.lock().checked()?.push("payload_return");
            Ok(())
        }

        /// Releases modeled selection; panics if it was not active.
        fn end_pixels(&mut self) { self.bus.end_pixels(); }
    }

    /// Invalid protocol traffic must fail independently of boundary injection.
    ///
    /// The model rejects malformed windows and out-of-order writes without
    /// publishing a command or corrupting the last complete pixel.
    ///
    /// # Errors
    /// Returns an unexpected rejection cause, cursor update or selection change.
    #[test]
    fn model_rejects_malformed_commands_and_overflow_without_partial_pixels() -> Result<(), String> {
        let mut bus = ModelBus::new(None);
        check_eq!(run(bus.pixels(&[1, 2], None::<fn()>))?, Err("unselected payload"));
        check_eq!(run(bus.command(0x36, &[]))?, Err("invalid MADCTL"));
        check_eq!(run(bus.command(0x36, &[0xFF]))?, Err("invalid MADCTL"));
        check_eq!(run(bus.command(0x2A, &[0, 0]))?, Err("invalid address length"));
        check_eq!(run(bus.command(0x2B, &[0, 1, 0, 0]))?, Err("reversed window"));
        check_eq!(run(bus.command(0xFE, &[0; 4]))?, Err("unexpected command"));
        check!(bus.commands.is_empty());
        check_eq!(run(bus.begin_pixels())?, Ok(()));
        check_eq!(run(bus.begin_pixels())?, Err("selection already active"));
        check_eq!(run(bus.command(0x36, &[0x00]))?, Err("command during pixel selection"));
        check_eq!(run(bus.pixels(&[0xAB], None::<fn()>))?, Err("odd byte length"));
        check_eq!(bus.cursor, [0, 0]);
        check_eq!(bus.payload_bytes, 0);
        check_eq!(run(bus.pixels(&[0xCA, 0xFE], None::<fn()>))?, Ok(()));
        check_eq!(run(bus.pixels(&[0, 0], None::<fn()>))?, Err("pixel outside window"));
        check_eq!(bus.panel.get(..4).checked()?, &[0xCA, 0xFE, 0, 0]);
        check_eq!(bus.payload_bytes, 2);
        bus.end_pixels();
        check!(!bus.active);
        Ok(())
    }

    /// The immediate model must remain inert when a future is dropped before polling.
    ///
    /// # Errors
    /// Returns an unexpected command, selection, callback, byte count or operation count.
    #[test]
    fn model_unpolled_operations_leave_selection_and_payload_untouched() -> Result<(), String> {
        let mut bus = ModelBus::new(None);
        let callback = Cell::new(false);
        drop(bus.command(0x36, &[0]));
        drop(bus.begin_pixels());
        check_eq!(bus.operations, 0);
        check!(bus.commands.is_empty());
        check!(!bus.active);
        run(bus.begin_pixels())?.checked()?;
        drop(bus.pixels(&[1, 2], Some(|| callback.set(true))));
        check!(!callback.get());
        check_eq!(bus.operations, 1);
        check_eq!(bus.payload_bytes, 0);
        check!(bus.active);
        bus.end_pixels();
        Ok(())
    }
}
