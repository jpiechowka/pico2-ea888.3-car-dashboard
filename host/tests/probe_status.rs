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
//! Probe RGB qualification, fault precedence and cross-thread latch conservation.

#[path = "../../firmware/ble-probe/src/report_delivery.rs"]
pub mod bridge;
#[path = "../../firmware/ble-probe/src/capture_reply.rs"]
pub mod capture_reply;
#[path = "../../firmware/ble-probe/src/reports.rs"]
pub mod reports;
#[path = "../../firmware/ble-probe/src/status.rs"]
pub mod status;

#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;
#[cfg(test)]
mod tests {
    //! Verify active-low RGB levels, fault priority, coherent snapshots and the precise evidence needed for green.
    use super::checks::{Checked as _, check, check_eq};
    extern crate alloc;
    use std::sync::Barrier;
    use std::thread;

    use dashboard_core::ble::canyonero::collection::{ReadStatus, Submission};
    use dashboard_core::ble::canyonero::reads::ReadId;
    use dashboard_core::ble::canyonero::trace::Step;
    use dashboard_core::ble::canyonero::{CleanupOutcome, Fault as InfoFault, Reason, Stage};
    use dashboard_core::discovery::{capture_ui as cap, *};

    use self::alloc::sync::Arc;
    use super::bridge;
    use super::reports::ScanReport;
    use super::status::Status;

    /// Publishes `model` with a fresh live capture UI into `status`.
    /// Returns active-low RGB levels at 0 ms without an external fatal fault.
    fn levels(
        status: &Status,
        model: &Probe,
    ) -> [bool; 3] {
        status.publish(model, &cap::CaptureUi::new());
        status.levels(0, false)
    }

    /// Scan-only faults retain a 500 ms red phase across healthy activity until recovery.
    ///
    /// # Errors
    /// Returns an error for a changed scan blink phase, a missing latch or failed recovery.
    #[test]
    fn scan_only_faults_blink_slowly_and_remain_latched_across_healthy_publications() -> Result<(), String> {
        for fault in [Fault::Scan, Fault::Advertisement] {
            let status = Status::new();
            let mut model = start(&status)?;
            inventory(&status, &mut model)?;
            status.record(fault);
            check_eq!(status.error_latch(), ErrorLatch::ScanOnly);
            for phase in [
                RadioPhase::Scanning,
                RadioPhase::Paused,
                RadioPhase::Connecting,
                RadioPhase::Disconnecting,
            ] {
                model.state_mut().phase = phase;
                status.publish(&model, &cap::CaptureUi::new());
                for at in [0, 499, 1000, u64::MAX - 615] {
                    check_eq!(status.levels(at, false), [false, true, true], "on at {at}");
                }
                for at in [500, 999, 1500] {
                    check_eq!(status.levels(at, false), [true; 3], "off at {at}");
                }
            }
            check_eq!(
                status
                    .input(&mut model, Input::Recover, 1600)
                    .map(|request| request.action),
                Some(Action::Scan(true))
            );
            check_eq!(status.error_latch(), ErrorLatch::None);
            model.state_mut().phase = RadioPhase::Scanning;
            check_eq!(levels(&status, &model), [true, true, false]);
            status.record(Fault::Scan);
            status.publish(&model, &cap::CaptureUi::new());
            check_eq!(status.levels(500, false), [true; 3]);
        }
        Ok(())
    }

    /// Non-scan faults override scan blinking in either order; fatal status overrides both patterns.
    ///
    /// # Errors
    /// Returns an error for incorrect steady-red or terminal-blink priority over scan faults.
    #[test]
    fn non_scan_faults_override_scan_blink_and_fatal_overrides_both() -> Result<(), String> {
        for fault in [
            Fault::Probe,
            Fault::Capacity,
            Fault::Storage,
            Fault::Usb,
            Fault::Encoder,
            Fault::Timing,
            Fault::Watchdog,
        ] {
            for scan_first in [false, true] {
                let status = Status::new();
                status.record(if scan_first { Fault::Scan } else { fault });
                status.record(if scan_first { fault } else { Fault::Advertisement });
                check_eq!(status.error_latch(), ErrorLatch::Other);
                check_eq!(status.levels(500, false), [false, true, true]);
                check_eq!(status.levels(125, true), [true; 3]);
                check_eq!(status.levels(250, true), [false, true, true]);
            }
        }
        Ok(())
    }

    /// Exercise every activity, fault mask and terminal override on both sides of each half-period.
    ///
    /// # Errors
    /// Returns an error on priority inversion, incorrect pin polarity, aliasing or loss of the first cause.
    #[test]
    fn fault_matrix_overrides_every_activity_and_all_nine_sources() -> Result<(), String> {
        let mut live = Probe::new();
        let idle = cap::CaptureUi::new();
        let mut busy = cap::CaptureUi::new();
        let context = cap::Context {
            save: cap::SaveAvailability::NoPeer,
            revision: 1,
        };
        check!(busy.input(cap::Input::XHold, 0, context).is_some());
        let complete = paused_identity(&Status::new())?;
        for bits in 0_u16..=511 {
            let status = Status::new();
            let mut first = None;
            for fault in Fault::ALL.into_iter().rev() {
                if bits & fault.bit() != 0 {
                    status.record(fault);
                    first = first.or(Some(fault));
                }
            }
            let latch = status.fault_latch();
            check_eq!(latch.bits(), bits);
            check_eq!(latch.first(), first);
            for (phase, activity) in [
                (RadioPhase::Starting, ProbeActivity::Working),
                (RadioPhase::Stopping, ProbeActivity::Working),
                (RadioPhase::Connecting, ProbeActivity::Working),
                (RadioPhase::Discovering, ProbeActivity::Working),
                (RadioPhase::Disconnecting, ProbeActivity::Working),
                (RadioPhase::Scanning, ProbeActivity::Scanning),
                (RadioPhase::Paused, ProbeActivity::Paused),
                (RadioPhase::Fault, ProbeActivity::Terminal),
            ] {
                live.state_mut().phase = phase;
                let pending = if phase == RadioPhase::Fault {
                    ProbeActivity::Terminal
                } else {
                    ProbeActivity::Storage
                };
                for (model, ui, expected) in [
                    (&live, &idle, activity),
                    (&live, &busy, pending),
                    (&complete, &idle, ProbeActivity::Complete),
                ] {
                    status.publish(model, ui);
                    check_eq!(ProbeActivity::capture(model, ui), expected);
                    check_eq!(status.fault_latch(), latch);
                    check_eq!(ProbeActivity::from_code(expected.code()), expected);
                    verify_pins(&status, expected, bits)?;
                }
            }
        }
        for code in 6_u8..=u8::MAX {
            check_eq!(ProbeActivity::from_code(code), ProbeActivity::Terminal);
        }
        Ok(())
    }

    /// Compare active-low `status` pins against `activity` and the independent persisted mask `bits`.
    ///
    /// # Errors
    /// Returns an error if active time, priority or the off phase disagrees with the board contract.
    fn verify_pins(
        status: &Status,
        activity: ProbeActivity,
        bits: u16,
    ) -> Result<(), String> {
        for now in [0_u64, 124, 125, 249, 250, 499, 500, 999, 1000, u64::MAX] {
            let fast = [now.strict_rem(250) >= 125, true, true];
            let dark = now.strict_rem(1000) >= 500;
            let expected = if activity == ProbeActivity::Terminal {
                fast
            } else if bits & !0x102 != 0 {
                [false, true, true]
            } else if bits != 0 {
                [dark, true, true]
            } else {
                match activity {
                    ProbeActivity::Working => [true, true, dark],
                    ProbeActivity::Scanning => [true, true, false],
                    ProbeActivity::Paused => [false, false, true],
                    ProbeActivity::Storage => [false, true, false],
                    ProbeActivity::Complete => [true, false, true],
                    ProbeActivity::Terminal => fast,
                }
            };
            check_eq!(status.levels(now, false), expected, "{activity:?} {bits} {now}");
            check_eq!(status.levels(now, true), fast, "terminal {activity:?} {bits} {now}");
        }
        Ok(())
    }

    /// Encodes one synthetic peer into `bytes` and returns the payload length
    /// and validated saved page count claimed by a successful Load.
    ///
    /// # Errors
    /// Returns any fixture encoding, range or decoding failure.
    fn encode_advertisement(bytes: &mut [u8]) -> Result<(usize, usize), String> {
        let mut state = Probe::new();
        state.state_mut().catalog.observe(Advertisement::new(
            Peer {
                address: [1; 6],
                random: false,
            },
            ReportKind::Connectable,
            -20,
            &[],
            0,
        ));
        let build = capture::BuildIdentity {
            source_digest: [0; 32],
            source_identity_available: false,
            cpu_hz: 150_000_000,
            spi_hz: 37_500_000,
            profile: capture::BuildProfile::Stock,
        };
        let mut scratch = capture::Decoder::new();
        let length = scratch.encode(&state, build, 10, bytes).checked()?;
        let pages = saved_page_count(&scratch.decode(bytes.get(..length).checked()?).checked()?);
        Ok((length, pages))
    }

    /// Publishes an old bufferless Reset `reply` to `mailbox` after a successful load.
    ///
    /// # Errors
    /// Returns an error if `status` changes the visible `captures` screen,
    /// revokes the existing `lease`, records a fault or retains the envelope.
    fn late_reset_after_load(
        reply: &'static mut super::capture_reply::Reply,
        mailbox: &super::capture_reply::Mailbox,
        status: &Status,
        captures: &mut cap::CaptureUi,
        lease: &mut capture::SavedLease<'static>,
    ) -> Result<(), String> {
        use core::pin::pin;
        use core::task::{Context, Waker};
        check_eq!(captures.screen(), cap::Screen::Saved);
        check_eq!(lease.view().checked()?.metadata().captured_at_ms, 10);
        reply.id = 1;
        reply.length = 0;
        reply.completion = cap::Completion::reset();
        check!(reply.buffer.is_none());
        let mut delayed = pin!(mailbox.publish(reply));
        let mut cx = Context::from_waker(Waker::noop());
        check!(delayed.as_mut().poll(&mut cx).is_pending());
        status.receive_capture(captures, lease, mailbox);
        check!(delayed.as_mut().poll(&mut cx).is_ready());
        check_eq!(captures.screen(), cap::Screen::Saved);
        check_eq!(lease.view().checked()?.metadata().captured_at_ms, 10);
        check_eq!(status.fault_latch(), FaultLatch::EMPTY);
        Ok(())
    }

    /// Exercise the UI's actual byte return path under stale, late, malformed
    /// and failed replies. Only a current visible validated load may be rendered.
    ///
    /// # Errors
    /// Reports lost ownership, wrong fault class or stale saved-page admission.
    #[test]
    fn storage_reply_requires_a_visible_matching_validated_load() -> Result<(), String> {
        use core::pin::pin;
        use core::task::{Context, Poll, Waker};

        use super::capture_reply::{Mailbox, Reply};
        for scenario in [
            "valid",
            "stale",
            "hidden",
            "expired",
            "corrupt",
            "missing",
            "malformed",
            "wrong-count",
            "short",
            "oversized",
            "failed",
        ] {
            let status = Status::new();
            let mut captures = cap::CaptureUi::new();
            let context = cap::Context {
                revision: 1,
                save: cap::SaveAvailability::NoPeer,
            };
            check_eq!(
                captures.input(cap::Input::XHold, 0, context),
                Some(cap::Action::Refresh { id: 1 })
            );
            check!(captures.complete(
                1,
                cap::Completion::listed([cap::Slot::Saved { generation: 1 }; 4], [None; 4])
            ));
            check_eq!(
                captures.input(cap::Input::Click, 1, context),
                Some(cap::Action::Load { id: 2, slot: 0 })
            );
            if scenario == "hidden" {
                check_eq!(captures.input(cap::Input::Back, 2, context), None);
            }
            if scenario == "expired" {
                status.check_owner(&mut captures, cap::OPERATION_TIMEOUT_MS.saturating_add(1));
            }
            let bytes = Box::leak(Box::new([0; capture_store::PAYLOAD_MAX]));
            let (length, pages) = encode_advertisement(bytes)?;
            let mut lease = capture::SavedLease::new(Box::leak(Box::new(capture::Decoder::new())), bytes);
            let returning = lease.parts().1.take().checked()?;
            if scenario == "corrupt" {
                *returning.first_mut().checked()? ^= 1;
            }
            let mailbox = Mailbox::new();
            let reply = Box::leak(Box::new(Reply::new()));
            reply.id = if scenario == "stale" { 3 } else { 2 };
            reply.length = match scenario {
                "short" => length.checked_sub(1).checked()?,
                "oversized" => usize::MAX,
                _ => length,
            };
            reply.completion = match scenario {
                "failed" => cap::Completion::failed(cap::UiError::Storage),
                "malformed" => cap::Completion::loaded(0),
                "wrong-count" => cap::Completion::loaded(pages.checked_add(1).checked()?),
                _ => cap::Completion::loaded(pages),
            };
            reply.buffer = (scenario != "missing").then_some(returning);
            let mut send = pin!(mailbox.publish(reply));
            let mut cx = Context::from_waker(Waker::noop());
            check!(send.as_mut().poll(&mut cx).is_pending());
            status.receive_capture(&mut captures, &mut lease, &mailbox);
            let Poll::Ready(returned) = send.as_mut().poll(&mut cx) else {
                return Err("unreturned envelope".into());
            };
            check!(returned.buffer.is_none());
            status.receive_capture(&mut captures, &mut lease, &mailbox);
            if scenario == "valid" {
                late_reset_after_load(returned, &mailbox, &status, &mut captures, &mut lease)?;
            }
            check_eq!(lease.view().is_some(), scenario == "valid", "{scenario}");
            check_eq!(lease.parts().1.is_some(), scenario != "missing", "{scenario}");
            check_eq!(
                captures.screen() == cap::Screen::Saved,
                scenario == "valid",
                "{scenario}"
            );
            check_eq!(
                captures.pending().is_some(),
                matches!(
                    scenario,
                    "stale" | "malformed" | "corrupt" | "missing" | "wrong-count" | "short" | "oversized"
                ),
                "{scenario}"
            );
            check_eq!(
                status.fault_latch() == FaultLatch::EMPTY,
                matches!(scenario, "valid" | "stale" | "hidden")
            );
        }
        Ok(())
    }

    /// Scanning energizes only blue under the board's active-low electrical convention.
    ///
    /// # Errors
    /// Returns an error for a high blue output or another active channel while scanning.
    #[test]
    fn scanning_drives_only_the_active_low_blue_channel() -> Result<(), String> {
        let status = Status::new();
        let mut model = Probe::new();
        model.state_mut().phase = RadioPhase::Scanning;
        check_eq!(levels(&status, &model), [true, true, false]);
        Ok(())
    }

    /// A queue can contain a stale event ahead of current evidence. Admission must continue in FIFO order.
    ///
    /// # Errors
    /// Returns an error for an incorrect phase, stale fault, dropped current generation or retained queue entry.
    #[test]
    fn bounded_queue_rejects_stale_events_and_applies_remaining_rows_in_order() -> Result<(), String> {
        use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
        use embassy_sync::channel::Channel;
        let queue: Channel<CriticalSectionRawMutex, Event, 3> = Channel::new();
        let status = Status::new();
        let mut model = Probe::new();
        for (revision, phase, error) in [
            (0, RadioPhase::Fault, ProbeError::Discovery),
            (1, RadioPhase::Paused, ProbeError::None),
            (1, RadioPhase::Scanning, ProbeError::None),
        ] {
            queue.try_send(Event::State { revision, phase, error }).checked()?;
        }
        status.drain::<false, false, _>(&mut model, &queue);
        check!(queue.is_empty());
        check_eq!(model.state().phase, RadioPhase::Scanning);
        check_eq!(status.fault_latch(), FaultLatch::EMPTY);
        check_eq!(levels(&status, &model), [true, true, false]);
        Ok(())
    }
    /// Invalid suffixes latch once, including rejected old reports. Stale generations,
    /// paused scans and reports for a different address type cannot cross recovery.
    ///
    /// # Errors
    /// Returns an incorrect queue order, fault priority, recovered state or packet name.
    #[test]
    fn scan_delivery_preserves_recovery_and_malformed_prefixes() -> Result<(), String> {
        use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
        use embassy_sync::channel::Channel;
        let queue: Channel<CriticalSectionRawMutex, ScanReport, 5> = Channel::new();
        let status = Status::new();
        let mut model = Probe::new();
        let peer = Peer {
            address: [7; 6],
            random: true,
        };
        let mixed = [1, 9, 2, 8, b'S', 2, 9, b'C', 2, 9, b'D', 8, 1];
        let send = |revision, kind, at_ms, data: &[u8]| {
            queue.try_send(ScanReport {
                revision,
                report: Advertisement::new(peer, kind, -40, data, at_ms),
            })
        };
        send(0, ReportKind::Connectable, 1, &[10]).checked()?;
        send(1, ReportKind::Connectable, 2, &mixed).checked()?;
        send(1, ReportKind::ScanResponse, 3, &[2, 8, b'R']).checked()?;
        send(1, ReportKind::Connectable, 4, &[0, 0xFF]).checked()?;
        send(1, ReportKind::Connectable, 1, &[2, 9, b'O']).checked()?;
        status.drain_reports(&mut model, &queue);
        let device = model.selected_device().checked()?;
        check_eq!(device.name(), "C");
        check_eq!(device.reports, 3);
        check_eq!(device.advertisement.as_slice(), &[0, 0xFF]);
        check_eq!(status.fault_latch().first(), Some(Fault::Advertisement));
        let active = status.input(&mut model, Input::Recover, 10).checked()?.revision;
        send(1, ReportKind::Connectable, 11, &mixed).checked()?;
        send(active, ReportKind::ScanResponse, 12, &[0, 0xFF]).checked()?;
        status.drain_reports(&mut model, &queue);
        check!(model.selected_device().is_none());
        check_eq!(status.fault_latch(), FaultLatch::EMPTY);
        let paused = status.input(&mut model, Input::Back, 13).checked()?.revision;
        send(active, ReportKind::Connectable, 14, &mixed).checked()?;
        send(paused, ReportKind::Connectable, 15, &mixed).checked()?;
        status.drain_reports(&mut model, &queue);
        check_eq!(status.fault_latch(), FaultLatch::EMPTY);
        check!(model.selected_device().is_none());
        check!(queue.is_empty());
        Ok(())
    }

    /// Verify two full-width queue drains, exact peer order, address-type separation
    /// and malformed scan priority over catalogue overflow.
    ///
    /// # Errors
    /// Returns an error for a changed peer, lost raw data, missing overflow or incorrect first cause.
    #[test]
    fn narrow_scan_queue_preserves_fifo_and_latches_first_cause_at_capacity() -> Result<(), String> {
        use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
        use embassy_sync::channel::Channel;
        let queue: Channel<CriticalSectionRawMutex, ScanReport, 32> = Channel::new();
        let status = Status::new();
        let mut model = Probe::new();
        for base in [0_u8, 32] {
            for ordinal in 0_u8..32 {
                let id = base.checked_add(ordinal).checked()?;
                let peer = Peer {
                    address: [id >> 1_u32; 6],
                    random: id & 1 != 0,
                };
                let mut packet = [2, 9, id, 0];
                if id == 48 {
                    packet[3] = 9;
                }
                queue
                    .try_send(ScanReport {
                        revision: 1,
                        report: Advertisement::new(peer, ReportKind::Connectable, -40, &packet, u64::from(id)),
                    })
                    .checked()?;
            }
            check_eq!(queue.len(), 32);
            status.drain_reports(&mut model, &queue);
            check!(queue.is_empty());
        }
        check_eq!(model.state().catalog.devices().len(), 48);
        for (index, device) in model.state().catalog.devices().iter().enumerate() {
            let id = u8::try_from(index).checked()?;
            check_eq!(device.peer.address, [id >> 1_u32; 6]);
            check_eq!(device.peer.random, id & 1 != 0);
            check_eq!(device.advertisement.as_slice(), &[2, 9, id, 0]);
            check_eq!(device.cached_name.checked()?.data.as_slice(), &[id]);
        }
        check_eq!(model.state().catalog.overflow_reports(), 16);
        check_eq!(status.fault_latch().first(), Some(Fault::Advertisement));
        check_eq!(
            status.fault_latch().bits(),
            Fault::Advertisement.bit() | Fault::Capacity.bit()
        );
        Ok(())
    }

    /// Return success when stale updates have no effects, and only the declared image and
    /// active live action can accept identity or collection events from the reliable queue.
    ///
    /// # Errors
    /// Report incorrect admission, accidental generation advance or failure to latch a rejection.
    #[test]
    fn live_capabilities_and_active_action_fence_extension_events() -> Result<(), String> {
        use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
        use embassy_sync::channel::Channel;
        for (identity, collector, collect_action, expect_identity, expect_collection) in [
            (false, false, false, false, false),
            (false, true, true, false, false),
            (true, false, true, true, false),
            (true, true, false, true, false),
            (true, true, true, true, true),
        ] {
            let status = Status::new();
            let mut probe = start(&status)?;
            let original = probe.state().request;
            probe.state_mut().identity_mode = true;
            probe.state_mut().collection_enabled = true;
            if collect_action {
                probe.state_mut().request.action = Action::Collect(original.action.peer().checked()?);
            }
            let queue: Channel<CriticalSectionRawMutex, Event, 3> = Channel::new();
            let start = InspectionItem::Identity(identity::Update::Start { at_ms: 20 });
            for (revision, item) in [
                (original.revision.saturating_sub(1), start),
                (original.revision, start),
                (
                    original.revision,
                    InspectionItem::Collection(collection::Update::Start { at_ms: 21 }),
                ),
            ] {
                queue.try_send(Event::Item { revision, item }).checked()?;
            }
            match (identity, collector) {
                (false, false) => status.drain::<false, false, _>(&mut probe, &queue),
                (false, true) => status.drain::<false, true, _>(&mut probe, &queue),
                (true, false) => status.drain::<true, false, _>(&mut probe, &queue),
                (true, true) => status.drain::<true, true, _>(&mut probe, &queue),
            }
            let inspection = &probe.state().inspection;
            check_eq!(probe.state().request.revision, original.revision);
            check_eq!(inspection.identity.is_some(), expect_identity);
            check_eq!(inspection.collection.is_some(), expect_collection);
            check_eq!(
                inspection.malformed,
                u32::from(!expect_identity) + u32::from(!expect_collection)
            );
            check_eq!(status.fault_latch() == FaultLatch::EMPTY, expect_collection);
            check!(queue.is_empty());
        }
        Ok(())
    }

    /// Borrowed delivery rejects stale payloads, retains copied evidence and never changes request authority.
    ///
    /// # Errors
    /// Returns an error for admission of a stale event or borrowed data lost after the source changes.
    #[test]
    fn borrowed_events_preserve_generation_and_evidence_after_source_reuse() -> Result<(), String> {
        let status = Status::new();
        let mut model = start(&status)?;
        inventory(&status, &mut model)?;
        let request = model.state().request;
        let mut source = Event::Item {
            revision: request.revision - 1,
            item: InspectionItem::Value(InfoValue {
                service_start: 1,
                handle: 3,
                uuid: 0x2A00,
                value: Payload::new(b"retained"),
                result: ReadResult::Ok,
                failure: None,
                elapsed_ms: 7,
            }),
        };
        status.event::<&Event>(&mut model, &source);
        check!(model.state().inspection.values.is_empty());
        check_eq!(status.error_latch(), ErrorLatch::None);
        let Event::Item { item, revision: _ } = source else {
            return Err("missing value event".into());
        };
        source = Event::Item {
            revision: request.revision,
            item,
        };
        status.event::<&Event>(&mut model, &source);
        source = Event::Complete {
            revision: request.revision,
            limited: false,
        };
        status.event::<&Event>(&mut model, &source);
        check_eq!(
            model.state().inspection.values.first().checked()?.value.as_slice(),
            b"retained"
        );
        check!(model.state().inspection.complete);
        check_eq!(model.state().request, request);
        status.event::<&Event>(
            &mut model,
            &Event::InspectionEnd {
                revision: request.revision,
                at_ms: 30,
                cleanup_complete: false,
                disconnect_reason: None,
            },
        );
        check_eq!(status.error_latch(), ErrorLatch::Other);
        check_eq!(model.state().request, request);
        Ok(())
    }

    /// Returns a model inspecting the selected public peer after a click at 20 ms.
    /// `status` receives scanning/report/input transitions; no transport is opened.
    ///
    /// # Errors
    /// Reports failure to start an inspection with the advertised peer.
    fn start(status: &Status) -> Result<Probe, String> {
        let mut model = Probe::new();
        status.event(
            &mut model,
            Event::State {
                revision: 1,
                phase: RadioPhase::Scanning,
                error: ProbeError::None,
            },
        );
        status.event(
            &mut model,
            Event::Report {
                revision: 1,
                report: Advertisement::new(
                    Peer {
                        address: [1, 2, 3, 4, 5, 6],
                        random: false,
                    },
                    ReportKind::Connectable,
                    -40,
                    &[2, 1, 2],
                    10,
                ),
            },
        );
        check!(matches!(
            status.input(&mut model, Input::Click, 20).map(|request| request.action),
            Some(Action::Inspect(_))
        ));
        Ok(model)
    }
    /// Delivers `item` to `model` under its current request generation through `status` fault observation.
    fn event(
        status: &Status,
        model: &mut Probe,
        item: InspectionItem,
    ) {
        status.event(
            model,
            Event::Item {
                revision: model.state().request.revision,
                item,
            },
        );
    }
    /// Populates `model` with link, GAP service/name characteristic and four completed stages.
    /// `status` observes each current-generation item; link starts at 25 ms with ATT MTU 23.
    ///
    /// # Errors
    /// Returns an error for malformed service or characteristic UUID bytes.
    fn inventory(
        status: &Status,
        model: &mut Probe,
    ) -> Result<(), String> {
        event(
            status,
            model,
            InspectionItem::Link(LinkInfo {
                connected_at_ms: 25,
                connect_elapsed_ms: 5,
                interval_us: 30_000,
                latency: 0,
                supervision_timeout_us: 4_000_000,
                att_mtu: Some(23),
            }),
        );
        event(
            status,
            model,
            InspectionItem::Service(Service {
                start: 1,
                end: 4,
                uuid: Uuid::from_wire(&[0, 0x18]).checked()?,
            }),
        );
        event(
            status,
            model,
            InspectionItem::Characteristic(Characteristic {
                service_start: 1,
                declaration: 2,
                handle: 3,
                properties: 2,
                uuid: Uuid::from_wire(&[0, 0x2A]).checked()?,
            }),
        );
        for stage in [
            InventoryStage::Services,
            InventoryStage::Characteristics,
            InventoryStage::Descriptors,
            InventoryStage::Reads,
        ] {
            event(status, model, InspectionItem::StageComplete(stage));
        }
        Ok(())
    }
    /// Reports terminal cleanup for `model` at 50 ms through `status`, with reason 0x16.
    /// `cleanup_complete` controls the independent cleanup acknowledgment.
    fn end(
        status: &Status,
        model: &mut Probe,
        cleanup_complete: bool,
    ) {
        status.event(
            model,
            Event::InspectionEnd {
                revision: model.state().request.revision,
                at_ms: 50,
                cleanup_complete,
                disconnect_reason: Some(0x16),
            },
        );
    }
    /// Reports completion then Paused for `model` through `status` at the current generation.
    /// `limited` marks capacity-limited enumeration, preventing clean success.
    fn complete(
        status: &Status,
        model: &mut Probe,
        limited: bool,
    ) {
        status.event(
            model,
            Event::Complete {
                revision: model.state().request.revision,
                limited,
            },
        );
        status.event(
            model,
            Event::State {
                revision: model.state().request.revision,
                phase: RadioPhase::Paused,
                error: ProbeError::None,
            },
        );
    }

    /// Connection and complete inventory remain non-green until acknowledged normal cleanup.
    ///
    /// # Errors
    /// Returns an error for green before complete cleanup, or rejection of an acknowledged normal disconnect.
    #[test]
    fn connection_and_inventory_cannot_turn_green_before_terminal_cleanup() -> Result<(), String> {
        let status = Status::new();
        let mut model = start(&status)?;
        for phase in [
            RadioPhase::Stopping,
            RadioPhase::Connecting,
            RadioPhase::Discovering,
            RadioPhase::Disconnecting,
        ] {
            model.state_mut().phase = phase;
            check_eq!(levels(&status, &model), [true, true, false]);
            check_eq!(status.levels(500, false), [true, true, true]);
        }
        inventory(&status, &mut model)?;
        complete(&status, &mut model, false);
        check_eq!(levels(&status, &model), [false, false, true]);
        end(&status, &mut model, true);
        check_eq!(levels(&status, &model), [true, false, true]);
        // Remote user termination after completed work is also a normal reason.
        model.state_mut().inspection.disconnect_reason = Some(0x13);
        model.state_mut().failure_context.disconnect_reason = Some(0x13);
        check_eq!(levels(&status, &model), [true, false, true]);
        Ok(())
    }

    /// A separately selected identity image cannot qualify green using standard GATT alone.
    ///
    /// # Errors
    /// Returns an error for green without identity evidence or failure to latch a partial INFO fault.
    #[test]
    fn identity_image_requires_its_own_clean_result_and_latches_partial_failure() -> Result<(), String> {
        let status = Status::new();
        let mut model = start(&status)?;
        model.state_mut().identity_mode = true;
        inventory(&status, &mut model)?;
        end(&status, &mut model, true);
        complete(&status, &mut model, false);
        check!(levels(&status, &model) != [true, false, true]);
        model.state_mut().inspection.identity = Some(identity::Evidence::new(20));
        let revision = model.state().request.revision;
        status.event(
            &mut model,
            Event::Item {
                revision,
                item: InspectionItem::Identity(identity::Update::Stage {
                    stage: Stage::Closing,
                    at_ms: 30,
                    fault: Some(InfoFault {
                        stage: Stage::OpeningCoc,
                        reason: Reason::TimedOut,
                        at_ms: 30,
                    }),
                }),
            },
        );
        check!(status.fault_latch().contains(Fault::Probe));
        check_eq!(levels(&status, &model), [false, true, true]);
        Ok(())
    }

    /// Populates `model` with complete synthetic INFO and all scoped vendor reads through actual admission.
    /// `status` observes each event; final identity/link cleanup is deliberately left pending.
    ///
    /// # Errors
    /// Returns an error for invalid standard or vendor UUIDs and out-of-range handles.
    fn identity_ready(
        status: &Status,
        model: &mut Probe,
    ) -> Result<(), String> {
        use identity::{ChannelParameters, Update, VENDOR_UUIDS};
        model.state_mut().identity_mode = true;
        inventory(status, model)?;
        event(
            status,
            model,
            InspectionItem::Service(Service {
                start: 5,
                end: 20,
                uuid: Uuid::from_wire(&0xFFF1_u16.to_le_bytes()).checked()?,
            }),
        );
        for (index, uuid) in VENDOR_UUIDS.into_iter().enumerate() {
            let stride = u16::try_from(index).checked()?.checked_mul(2).checked()?;
            event(
                status,
                model,
                InspectionItem::Characteristic(Characteristic {
                    service_start: 5,
                    declaration: stride.checked_add(6).checked()?,
                    handle: stride.checked_add(7).checked()?,
                    properties: 2,
                    uuid: Uuid::from_wire(&uuid.to_le_bytes()).checked()?,
                }),
            );
        }
        event(status, model, InspectionItem::Identity(Update::Start { at_ms: 20 }));
        for (index, uuid) in VENDOR_UUIDS.into_iter().enumerate() {
            let stride = u16::try_from(index).checked()?.checked_mul(2).checked()?;
            event(
                status,
                model,
                InspectionItem::Identity(Update::Vendor(InfoValue {
                    service_start: 5,
                    handle: stride.checked_add(7).checked()?,
                    uuid,
                    value: Payload::new(&[1]),
                    result: ReadResult::Ok,
                    failure: None,
                    elapsed_ms: 1,
                })),
            );
        }
        for update in [
            Update::Channel(ChannelParameters {
                offered_mtu: 245,
                offered_mps: 247,
                offered_credits: 1,
                local_mtu: Some(245),
                local_mps: Some(247),
                peer_mtu: Some(245),
                peer_mps: Some(247),
                local_cid: None,
                peer_cid: None,
                local_credits: None,
                peer_credits: None,
            }),
            Update::RequestSubmitted { at_ms: 30 },
            Update::Sdu { length: 13 },
            Update::Chunk {
                offset: 0,
                bytes: Payload::new(b"\x1f\x91\x00\x09v\nm\nh\ns\nf"),
            },
            Update::Stage {
                stage: Stage::Closing,
                at_ms: 40,
                fault: None,
            },
        ] {
            event(status, model, InspectionItem::Identity(update));
        }
        Ok(())
    }

    /// Returns a selected synthetic collector with valid INFO pending final cleanup.
    /// `status` applies the setup observations through the actual fault-latching reducer.
    ///
    /// # Errors
    /// Reports missing peer, selection or INFO setup evidence.
    fn collector_ready(status: &Status) -> Result<Probe, String> {
        use collection::Update;
        let mut model = start(status)?;
        model.state_mut().collection_enabled = true;
        model.state_mut().request.action = Action::Collect(model.selected_device().checked()?.peer);
        identity_ready(status, &mut model)?;
        for update in [
            Update::Start { at_ms: 50 },
            Update::Voltage {
                millivolts: 12000,
                at_ms: 51,
            },
            Update::Opened { handle: 2, at_ms: 52 },
            Update::Configured { at_ms: 53 },
        ] {
            event(status, &mut model, InspectionItem::Collection(update));
        }
        Ok(model)
    }

    /// Publishes a complete response `raw` for closed manifest `id` through actual `status`/model admission.
    ///
    /// Request timestamps are consecutive from 54 ms; `result` is the correlated protocol outcome.
    /// `model` receives the ordered attempt, completion and raw response under its current revision.
    ///
    /// # Errors
    /// Returns an error for unrepresentable payload lengths or timestamp overflow.
    fn collector_row(
        status: &Status,
        model: &mut Probe,
        id: ReadId,
        result: ReadStatus,
        raw: &[u8],
    ) -> Result<(), String> {
        use collection::Update;
        let at = u64::try_from(id.index())
            .checked()?
            .checked_mul(3)
            .and_then(|offset| offset.checked_add(54))
            .checked()?;
        for update in [
            Update::Attempt { id, at_ms: at },
            Update::Submitted {
                id,
                at_ms: at.checked_add(1).checked()?,
            },
            Update::RowHeader {
                id,
                at_ms: at.checked_add(2).checked()?,
                status: result,
                length: u8::try_from(raw.len()).checked()?,
                pending: 0,
            },
            Update::Chunk {
                id,
                offset: 0,
                bytes: Payload::new(raw),
            },
        ] {
            event(status, model, InspectionItem::Collection(update));
        }
        Ok(())
    }

    /// Finishes the synthetic INFO lifecycle and link at 190 and 200 ms, retaining collection outcome independently.
    ///
    /// `status` applies actual latch policy to `model` while publishing terminal cleanup and completion.
    fn collector_cleanup(
        status: &Status,
        model: &mut Probe,
    ) {
        event(
            status,
            model,
            InspectionItem::Identity(identity::Update::End {
                at_ms: 190,
                cleanup: CleanupOutcome::Clean,
            }),
        );
        status.event(
            model,
            Event::InspectionEnd {
                revision: model.state().request.revision,
                at_ms: 200,
                cleanup_complete: true,
                disconnect_reason: Some(0x16),
            },
        );
        complete(status, model, false);
    }

    /// Returns a positive response to `id` with service byte 0x62, big-endian DID and value 1.
    fn positive(id: ReadId) -> [u8; 4] {
        let [high, low] = id.did().to_be_bytes();
        [0x62, high, low, 1]
    }
    /// Apply a completed INFO inspection with the collector enabled. Returns the paused live model.
    ///
    /// # Errors
    /// Returns an error if `status` does not report green before the next gesture.
    fn paused_identity(status: &Status) -> Result<Probe, String> {
        let mut model = start(status)?;
        model.state_mut().collection_enabled = true;
        identity_ready(status, &mut model)?;
        event(
            status,
            &mut model,
            InspectionItem::Identity(identity::Update::End {
                at_ms: 50,
                cleanup: CleanupOutcome::Clean,
            }),
        );
        end(status, &mut model, true);
        complete(status, &mut model, false);
        check_eq!(levels(status, &model), [true, false, true]);
        Ok(model)
    }

    /// A new request prompt and its expired or dismissed states cannot borrow the previous green.
    ///
    /// # Errors
    /// Returns an error if a prompt grants success, emits an unwanted request or hides a fault.
    #[test]
    fn amber_until_new_collect_gesture_and_after_expiry_or_dismissal() -> Result<(), String> {
        for expired in [true, false] {
            let status = Status::new();
            let mut model = paused_identity(&status)?;
            let previous = model.state().request;
            check_eq!(status.input(&mut model, Input::Collect, 100), None);
            check_eq!(model.state().screen, Screen::CollectionConfirm);
            check_eq!(levels(&status, &model), [false, false, true]);
            model.collection_presented(model.collection_prompt_id().checked()?, 101);
            if expired {
                model.expire_collection(15_100);
                check_eq!(status.input(&mut model, Input::Click, 15_101), None);
                check_eq!(model.state().screen, Screen::CollectionConfirm);
                check_eq!(levels(&status, &model), [false, false, true]);
                check_eq!(status.input(&mut model, Input::Back, 15_102), None);
                check_eq!(model.state().screen, Screen::List);
                check_eq!(levels(&status, &model), [false, false, true]);
                check_eq!(model.state().request, previous);
            } else {
                check!(matches!(
                    status
                        .input(&mut model, Input::Click, 102)
                        .map(|request| request.action),
                    Some(Action::Collect(_))
                ));
                check_eq!(levels(&status, &model), [true, true, false]);
                check_eq!(status.levels(500, false), [true; 3]);
            }
            check_eq!(status.fault_latch(), FaultLatch::EMPTY);
        }
        Ok(())
    }

    /// Returns a locally submitted CLOSE for a synthetic successful collector.
    fn close_submission() -> Submission {
        use dashboard_core::ble::canyonero::collection::{Command, SendState};
        Submission {
            command: Command::Close,
            state: SendState::LocallyComplete,
            attempted_at_ms: Some(140),
            completed_at_ms: Some(141),
        }
    }

    /// Publish synthetic terminal `bytes` for `model` under `status` with the indicated trace `step`.
    fn close_reply(
        status: &Status,
        model: &mut Probe,
        bytes: [u8; 5],
        step: Step,
    ) {
        use collection::Update;
        use dashboard_core::ble::canyonero::collection::EvidenceKind;
        use dashboard_core::ble::canyonero::trace::Trace;
        for update in [
            Update::TerminalHeader {
                kind: EvidenceKind::Envelope,
                length: 5,
            },
            Update::TerminalChunk {
                offset: 0,
                bytes: Payload::new(&bytes),
            },
            Update::Trace(Trace {
                step,
                ready_ms: Some(0),
                sent_ms: Some(1),
                first_ms: Some(2),
                opened_ms: Some(2),
                packets: 1,
                prepared: 32,
                last_ms: Some(90),
                ..Trace::new()
            }),
        ] {
            event(status, model, InspectionItem::Collection(update));
        }
    }

    /// Positive reads and the completed flag cannot disguise an absent or conflicting CLOSE.
    ///
    /// # Errors
    /// Returns an error for an invalid fixture or a missed fault.
    #[test]
    fn collector_rechecks_terminal_channel_submission_and_trace() -> Result<(), String> {
        use dashboard_core::ble::canyonero::collection::{Command, SendState};
        for case in 0_u8..8 {
            let status = Status::new();
            let mut model = collector_ready(&status)?;
            for id in ReadId::ALL {
                collector_row(&status, &mut model, id, ReadStatus::Positive, &positive(id))?;
            }
            let mut submission = close_submission();
            match case {
                1 => close_reply(&status, &mut model, [0x1F, 0xB1, 0, 1, 3], Step::Closed),
                2 => close_reply(&status, &mut model, [0x1F, 0xB0, 0, 1, 2], Step::Closed),
                3 => close_reply(&status, &mut model, [0x1F, 0xB1, 0, 1, 2], Step::Receive),
                4..=7 => {
                    close_reply(&status, &mut model, [0x1F, 0xB1, 0, 1, 2], Step::Closed);
                    match case {
                        4 => {
                            submission.state = SendState::InFlightUnknown;
                            submission.completed_at_ms = None;
                        }
                        5 => submission.command = Command::Open,
                        6 => submission.attempted_at_ms = Some(52),
                        _ => {}
                    }
                }
                _ => {}
            }
            event(
                &status,
                &mut model,
                InspectionItem::Collection(collection::Update::End {
                    at_ms: 150,
                    completed: true,
                    fault: None,
                    cleanup: CleanupOutcome::Clean,
                    last_submission: (case != 7).then_some(submission),
                }),
            );
            collector_cleanup(&status, &mut model);
            check_eq!(model.state().inspection.malformed, 0, "case {case}");
            check!(status.fault_latch().contains(Fault::Probe), "case {case}");
            check_eq!(levels(&status, &model), [false, true, true], "case {case}");
        }
        Ok(())
    }

    /// Actual RGB policy needs all 28 positive complete responses and both clean terminal lifecycles.
    ///
    /// # Errors
    /// Returns an error for incorrect row admission or green before both terminal acknowledgments.
    #[test]
    fn collector_green_requires_all_positive_responses_and_clean_terminal_evidence() -> Result<(), String> {
        let status = Status::new();
        let mut model = collector_ready(&status)?;
        for id in ReadId::ALL {
            collector_row(&status, &mut model, id, ReadStatus::Positive, &positive(id))?;
        }
        check!(levels(&status, &model) != [true, false, true]);
        close_reply(&status, &mut model, [0x1F, 0xB1, 0, 1, 2], Step::Closed);
        event(
            &status,
            &mut model,
            InspectionItem::Collection(collection::Update::End {
                at_ms: 150,
                completed: true,
                fault: None,
                cleanup: CleanupOutcome::Clean,
                last_submission: Some(close_submission()),
            }),
        );
        check!(levels(&status, &model) != [true, false, true]);
        collector_cleanup(&status, &mut model);
        check_eq!(model.state().inspection.malformed, 0);
        check_eq!(status.fault_latch(), FaultLatch::EMPTY);
        check_eq!(levels(&status, &model), [true, false, true]);
        Ok(())
    }

    /// Complete negatives, early close, incomplete raw publication and unknown writes remain red after cleanup.
    ///
    /// # Errors
    /// Returns an error for a malformed fixture, lost error latch or green after incomplete collection.
    #[test]
    fn collector_negative_early_close_partial_and_unknown_outcomes_never_turn_green() -> Result<(), String> {
        use collection::Update;
        use dashboard_core::ble::canyonero::collection::{Error, EvidenceKind};

        for case in 0_u8..5 {
            let status = Status::new();
            let mut model = collector_ready(&status)?;
            if case == 3 {
                event(
                    &status,
                    &mut model,
                    InspectionItem::Collection(Update::Attempt {
                        id: ReadId::ActiveSession,
                        at_ms: 54,
                    }),
                );
            } else {
                for id in ReadId::ALL {
                    if case == 1 {
                        collector_row(
                            &status,
                            &mut model,
                            id,
                            ReadStatus::SessionNotDefault,
                            &[0x62, 0xF1, 0x86, 3],
                        )?;
                        break;
                    }
                    if case == 2 {
                        for update in [
                            Update::Attempt { id, at_ms: 54 },
                            Update::Submitted { id, at_ms: 55 },
                            Update::RowHeader {
                                id,
                                at_ms: 56,
                                status: ReadStatus::Positive,
                                length: 4,
                                pending: 0,
                            },
                            Update::Chunk {
                                id,
                                offset: 0,
                                bytes: Payload::new(&[0x62, 0xF1]),
                            },
                        ] {
                            event(&status, &mut model, InspectionItem::Collection(update));
                        }
                        break;
                    }
                    if case == 0 && id == ReadId::OdxIdentifier {
                        collector_row(&status, &mut model, id, ReadStatus::Negative(0x31), &[0x7F, 0x22, 0x31])?;
                    } else {
                        collector_row(&status, &mut model, id, ReadStatus::Positive, &positive(id))?;
                    }
                }
            }
            if case == 4 {
                event(
                    &status,
                    &mut model,
                    InspectionItem::Collection(Update::TerminalHeader {
                        kind: EvidenceKind::Envelope,
                        length: 4,
                    }),
                );
                event(
                    &status,
                    &mut model,
                    InspectionItem::Collection(Update::TerminalChunk {
                        offset: 0,
                        bytes: Payload::new(&[0x1F]),
                    }),
                );
            }
            event(
                &status,
                &mut model,
                InspectionItem::Collection(Update::End {
                    at_ms: 150,
                    completed: matches!(case, 0 | 1 | 4),
                    fault: matches!(case, 2 | 3).then_some(Error::Cancelled),
                    cleanup: CleanupOutcome::Clean,
                    last_submission: None,
                }),
            );
            collector_cleanup(&status, &mut model);
            check_eq!(model.state().inspection.malformed, 0, "case {case}");
            check!(status.fault_latch().contains(Fault::Probe), "case {case}");
            check_eq!(levels(&status, &model), [false, true, true], "case {case}");
        }
        Ok(())
    }

    /// A clean INFO result becomes green only after link cleanup; saved views never reuse live success.
    ///
    /// # Errors
    /// Returns an error for premature live success, saved-view green or missed cleanup faults.
    #[test]
    fn clean_identity_requires_both_cleanup_observations_and_saved_view_stays_amber() -> Result<(), String> {
        use identity::Update;
        let status = Status::new();
        let mut model = start(&status)?;
        identity_ready(&status, &mut model)?;
        complete(&status, &mut model, false);
        check!(levels(&status, &model) != [true, false, true]);
        event(
            &status,
            &mut model,
            InspectionItem::Identity(Update::End {
                at_ms: 50,
                cleanup: CleanupOutcome::Clean,
            }),
        );
        check!(levels(&status, &model) != [true, false, true]);
        end(&status, &mut model, true);
        check_eq!(levels(&status, &model), [true, false, true]);
        let mut ui = cap::CaptureUi::new();
        check!(matches!(
            status.capture_input(
                &mut ui,
                cap::Input::XHold,
                60,
                cap::Context {
                    save: cap::SaveAvailability::Ready,
                    revision: 2,
                },
            ),
            Some(cap::Action::Refresh { id: _ })
        ));
        status.publish(&model, &ui);
        check!(status.levels(0, false) != [true, false, true]);
        model
            .state_mut()
            .inspection
            .identity
            .as_mut()
            .checked()?
            .metadata_mut()
            .cleanup = CleanupOutcome::TimedOut;
        check!(levels(&status, &model) != [true, false, true]);
        Ok(())
    }

    /// All termination bytes and absence retain inventory; only 0x13/0x16 qualify clean success.
    ///
    /// # Errors
    /// Returns an error for relabeled disconnect evidence or an incorrect terminal status.
    #[test]
    fn terminal_reason_is_checked_after_completed_inventory_without_losing_evidence() -> Result<(), String> {
        // Includes the observed 0x22 after all stages finished, HCI success (not a
        // valid clean-disconnect reason), unknown/reserved bytes and no reason.
        for reason in (0..=u8::MAX).map(Some).chain([None]) {
            let status = Status::new();
            let mut model = start(&status)?;
            inventory(&status, &mut model)?;
            let revision = model.state().request.revision;
            status.event(
                &mut model,
                Event::InspectionEnd {
                    revision,
                    at_ms: 50,
                    cleanup_complete: true,
                    disconnect_reason: reason,
                },
            );
            complete(&status, &mut model, false);
            check!(
                model.state().inspection.cleanup_complete,
                "ack is independent of reason"
            );
            check_eq!(model.state().inspection.disconnect_reason, reason);
            check_eq!(model.state().inspection.services.len(), 1);
            check_eq!(model.state().inspection.characteristics.len(), 1);
            check_eq!(model.state().inspection.stages, [true; 4]);
            if matches!(reason, Some(0x13 | 0x16)) {
                check!(model.state().failure.is_none());
                check_eq!(levels(&status, &model), [true, false, true]);
            } else {
                check!(!model.state().inspection.complete, "{reason:?}");
                check_eq!(model.state().error, ProbeError::Disconnected, "{reason:?}");
                check_eq!(
                    model.state().failure.checked()?.reason,
                    reason.map_or(FailureReason::Disconnected, FailureReason::DisconnectCode)
                );
                check_eq!(levels(&status, &model), [false, true, true]);
                check!(status.fault_latch().contains(Fault::Probe));
                check_eq!(
                    status.input(&mut model, Input::Back, 60).map(|request| request.action),
                    Some(Action::Scan(true))
                );
                check_eq!(levels(&status, &model), [false, true, true]);
                check_eq!(
                    status
                        .input(&mut model, Input::Recover, 70)
                        .map(|request| request.action),
                    Some(Action::Scan(true))
                );
                check_eq!(status.fault_latch(), FaultLatch::EMPTY);
            }
        }
        Ok(())
    }

    /// Local ingress failure before or after teardown prevents success without replacing the first cause.
    ///
    /// # Errors
    /// Returns an error for a hidden ingress error or replacement of the original failure.
    #[test]
    fn late_ingress_error_cannot_hide_behind_normal_disconnect_or_overwrite_first_failure() -> Result<(), String> {
        for prior in [
            None,
            Some(InspectionFailure::new(
                FailureStage::Characteristics,
                FailureReason::DeclarationOrder,
            )),
        ] {
            for context_first in [false, true] {
                let status = Status::new();
                let mut model = start(&status)?;
                inventory(&status, &mut model)?;
                let revision = model.state().request.revision;
                if let Some(failure) = prior {
                    status.event(&mut model, Event::Failure { revision, failure });
                }
                let context = Event::FailureContext {
                    revision,
                    context: ConnectionFailureContext {
                        local_error: Some(FailureReason::Codec),
                        disconnect_reason: Some(0x16),
                    },
                };
                if context_first {
                    status.event(&mut model, context);
                }
                end(&status, &mut model, true);
                complete(&status, &mut model, false);
                if !context_first {
                    status.event(&mut model, context);
                }
                // Later publication must neither restore success nor erase context.
                complete(&status, &mut model, false);
                check_eq!(
                    model.state().failure.checked()?.reason,
                    prior.map_or(FailureReason::Codec, |failure| failure.reason)
                );
                check_eq!(model.state().failure_context.local_error, Some(FailureReason::Codec));
                check_eq!(model.state().failure_context.disconnect_reason, Some(0x16));
                check!(!model.state().inspection.complete);
                check_eq!(levels(&status, &model), [false, true, true]);
            }
        }
        Ok(())
    }

    /// Recovery advances generation so stale terminal context cannot relatch or contaminate scanning.
    ///
    /// # Errors
    /// Returns an error for a stale terminal transition that changes the recovered scan.
    #[test]
    fn stale_terminal_context_and_disconnect_do_not_poison_recovered_scan() -> Result<(), String> {
        let status = Status::new();
        let mut model = start(&status)?;
        inventory(&status, &mut model)?;
        let revision = model.state().request.revision;
        check_eq!(
            status
                .input(&mut model, Input::Recover, 40)
                .map(|request| request.action),
            Some(Action::Scan(true))
        );
        status.event(
            &mut model,
            Event::FailureContext {
                revision,
                context: ConnectionFailureContext {
                    local_error: Some(FailureReason::Codec),
                    disconnect_reason: Some(0x22),
                },
            },
        );
        status.event(
            &mut model,
            Event::InspectionEnd {
                revision,
                at_ms: 50,
                cleanup_complete: true,
                disconnect_reason: Some(0x22),
            },
        );
        check!(model.state().failure.is_none());
        check_eq!(model.state().failure_context, ConnectionFailureContext::default());
        check_eq!(status.fault_latch(), FaultLatch::EMPTY);
        Ok(())
    }

    /// Green qualification independently rejects missing/abnormal/mismatched reasons and local errors.
    ///
    /// # Errors
    /// Returns an error for green for absent or conflicting termination observations.
    #[test]
    fn green_defensively_requires_reason_and_no_local_error_even_in_a_precompleted_model() -> Result<(), String> {
        for case in 0_u8..4 {
            let status = Status::new();
            let mut model = start(&status)?;
            inventory(&status, &mut model)?;
            end(&status, &mut model, true);
            complete(&status, &mut model, false);
            match case {
                0 => model.state_mut().inspection.disconnect_reason = Some(0x22),
                1 => model.state_mut().inspection.disconnect_reason = None,
                2 => model.state_mut().failure_context.disconnect_reason = Some(0x13),
                _ => model.state_mut().failure_context.local_error = Some(FailureReason::Codec),
            }
            check!(levels(&status, &model) != [true, false, true]);
        }
        Ok(())
    }

    /// Operation timeout remains the first failure; a failed connection needs no disconnect reason.
    ///
    /// # Errors
    /// Returns an error for replacement of earlier failure evidence or an invented disconnect requirement.
    #[test]
    fn first_operation_failure_survives_abnormal_teardown_and_failed_connect_needs_no_reason() -> Result<(), String> {
        for connected in [false, true] {
            let status = Status::new();
            let mut model = start(&status)?;
            if connected {
                inventory(&status, &mut model)?;
            }
            let revision = model.state().request.revision;
            let failure = InspectionFailure::new(
                if connected {
                    FailureStage::DeviceInfo
                } else {
                    FailureStage::Connect
                },
                FailureReason::Timeout,
            );
            status.event(&mut model, Event::Failure { revision, failure });
            status.event(
                &mut model,
                Event::InspectionEnd {
                    revision,
                    at_ms: 50,
                    cleanup_complete: true,
                    disconnect_reason: connected.then_some(0x22),
                },
            );
            complete(&status, &mut model, false);
            check_eq!(model.state().failure, Some(failure));
            check_eq!(model.state().error, ProbeError::Timeout);
            check_eq!(
                model.state().failure_context.disconnect_reason,
                connected.then_some(0x22)
            );
            check_eq!(levels(&status, &model), [false, true, true]);
        }
        Ok(())
    }

    /// Leaving a clean inspection restores blue scanning, then amber when explicitly paused.
    ///
    /// # Errors
    /// Returns an error for stale success after navigation or a wrong active-low scan or pause channel.
    #[test]
    fn completed_live_probe_returns_to_blue_on_back_and_amber_when_paused() -> Result<(), String> {
        let status = Status::new();
        let mut model = start(&status)?;
        inventory(&status, &mut model)?;
        end(&status, &mut model, true);
        complete(&status, &mut model, false);
        check_eq!(levels(&status, &model), [true, false, true]);
        check_eq!(
            status.input(&mut model, Input::Back, 100).map(|request| request.action),
            Some(Action::Scan(true))
        );
        let revision = model.state().request.revision;
        status.event(
            &mut model,
            Event::State {
                revision,
                phase: RadioPhase::Scanning,
                error: ProbeError::None,
            },
        );
        check_eq!(levels(&status, &model), [true, true, false]);
        check_eq!(
            status.input(&mut model, Input::Back, 101).map(|request| request.action),
            Some(Action::Scan(false))
        );
        let paused_revision = model.state().request.revision;
        status.event(
            &mut model,
            Event::State {
                revision: paused_revision,
                phase: RadioPhase::Paused,
                error: ProbeError::None,
            },
        );
        check_eq!(levels(&status, &model), [false, false, true]);
        Ok(())
    }

    /// Completed enumeration retains rejected/truncated read evidence and remains red.
    ///
    /// # Errors
    /// Returns an error for a rejected read or truncation masked by completed inventory.
    #[test]
    fn rejected_reads_and_truncation_cannot_hide_behind_complete_enumeration() -> Result<(), String> {
        for (result, failure, truncated) in [
            (ReadResult::Protected, Some(FailureReason::Att(5)), false),
            (ReadResult::Unavailable, Some(FailureReason::Att(2)), false),
            (ReadResult::Error, Some(FailureReason::Timeout), false),
            (ReadResult::Ok, None, true),
        ] {
            let status = Status::new();
            let mut model = start(&status)?;
            inventory(&status, &mut model)?;
            let mut value = Payload::new(b"test");
            value.truncated = truncated;
            event(
                &status,
                &mut model,
                InspectionItem::Value(InfoValue {
                    service_start: 1,
                    handle: 3,
                    uuid: 0x2A00,
                    value,
                    result,
                    failure,
                    elapsed_ms: 10,
                }),
            );
            end(&status, &mut model, true);
            complete(&status, &mut model, false);
            check!(
                model.state().inspection.complete,
                "enumeration and per-read outcome are distinct"
            );
            check_eq!(levels(&status, &model), [false, true, true]);
        }
        Ok(())
    }

    /// Fixed-size standard values qualify only at their exact lengths across all 0..=64-byte replies.
    ///
    /// # Errors
    /// Returns an error for an incorrect qualification at a fixed-width standard read boundary.
    #[test]
    fn successful_att_reply_with_invalid_standard_field_length_is_not_clean() -> Result<(), String> {
        for (service, uuid, required) in [
            (0x1800_u16, 0x2A01_u16, 2),
            (0x1800, 0x2A04, 8),
            (0x180A, 0x2A23, 8),
            (0x180A, 0x2A50, 7),
            (0x1801, 0x2B2A, 16),
        ] {
            for length in 0..=64 {
                let status = Status::new();
                let mut model = start(&status)?;
                inventory(&status, &mut model)?;
                model.state_mut().inspection.services.first_mut().checked()?.uuid =
                    Uuid::from_wire(&service.to_le_bytes()).checked()?;
                model.state_mut().inspection.characteristics.first_mut().checked()?.uuid =
                    Uuid::from_wire(&uuid.to_le_bytes()).checked()?;
                event(
                    &status,
                    &mut model,
                    InspectionItem::Value(InfoValue {
                        service_start: 1,
                        handle: 3,
                        uuid,
                        value: Payload::new([0; 64].get(..length).checked()?),
                        result: ReadResult::Ok,
                        failure: None,
                        elapsed_ms: 10,
                    }),
                );
                end(&status, &mut model, true);
                complete(&status, &mut model, false);
                check_eq!(model.state().inspection.values.len(), 1, "retain raw evidence");
                check_eq!(
                    levels(&status, &model),
                    if length == required {
                        [true, false, true]
                    } else {
                        [false, true, true]
                    },
                    "UUID {uuid:04X}, length {length}"
                );
            }
        }
        Ok(())
    }

    /// Every probe error stays latched through a successful retry; protected recovery clears it and peers.
    ///
    /// # Errors
    /// Returns an error for a cleared latch during retry or stale failure after explicit recovery.
    #[test]
    fn every_probe_failure_latches_across_retry_and_only_y_recovery_clears() -> Result<(), String> {
        for error in [
            ProbeError::Scan,
            ProbeError::Connect,
            ProbeError::Timeout,
            ProbeError::Discovery,
            ProbeError::Capacity,
            ProbeError::Disconnected,
            ProbeError::Cleanup,
            ProbeError::Transport,
            ProbeError::InvalidPeer,
        ] {
            let status = Status::new();
            let mut model = start(&status)?;
            let revision = model.state().request.revision;
            status.event(
                &mut model,
                Event::State {
                    revision,
                    phase: RadioPhase::Paused,
                    error,
                },
            );
            check_eq!(levels(&status, &model), [false, true, true]);
            check!(matches!(
                status.input(&mut model, Input::Click, 30).map(|request| request.action),
                Some(Action::Inspect(_))
            ));
            inventory(&status, &mut model)?;
            end(&status, &mut model, true);
            complete(&status, &mut model, false);
            check_eq!(levels(&status, &model), [false, true, true]);
            check_eq!(
                status
                    .input(&mut model, Input::Recover, 100)
                    .map(|request| request.action),
                Some(Action::Scan(true))
            );
            check_eq!(
                status.levels(0, false),
                [true, true, false],
                "clear also removes stale green activity"
            );
            check!(model.state().catalog.devices().is_empty());
            let scan_revision = model.state().request.revision;
            status.event(
                &mut model,
                Event::State {
                    revision: scan_revision,
                    phase: RadioPhase::Scanning,
                    error: ProbeError::None,
                },
            );
            check_eq!(levels(&status, &model), [true, true, false]);
        }
        Ok(())
    }

    /// Back and recovery invalidate late failure, cleanup and completion events from the prior generation.
    ///
    /// # Errors
    /// Returns an error if cancellation or recovery leaves an earlier request generation valid.
    #[test]
    fn cancel_and_recovery_reject_late_failure_and_completion_generations() -> Result<(), String> {
        for input in [Input::Back, Input::Recover] {
            let status = Status::new();
            let mut model = start(&status)?;
            let revision = model.state().request.revision;
            check_eq!(
                status.input(&mut model, input, 30).map(|request| request.action),
                Some(Action::Scan(true))
            );
            status.event(
                &mut model,
                Event::Failure {
                    revision,
                    failure: InspectionFailure::new(FailureStage::Connect, FailureReason::Timeout),
                },
            );
            status.event(
                &mut model,
                Event::InspectionEnd {
                    revision,
                    at_ms: 40,
                    cleanup_complete: false,
                    disconnect_reason: None,
                },
            );
            status.event(
                &mut model,
                Event::Complete {
                    revision,
                    limited: true,
                },
            );
            let current = model.state().request.revision;
            status.event(
                &mut model,
                Event::State {
                    revision: current,
                    phase: RadioPhase::Scanning,
                    error: ProbeError::None,
                },
            );
            check_eq!(levels(&status, &model), [true, true, false]);
        }
        Ok(())
    }

    /// Missing stages, malformed declarations, omissions, incomplete cleanup and limited results latch red.
    ///
    /// # Errors
    /// Returns an error if malformed or incomplete inventory evidence fails to latch a fault.
    #[test]
    fn short_invalid_limited_and_missing_stage_results_are_red() -> Result<(), String> {
        for case in 0_u8..5 {
            let status = Status::new();
            let mut model = start(&status)?;
            inventory(&status, &mut model)?;
            match case {
                0 => *model.state_mut().inspection.stages.get_mut(2).checked()? = false,
                1 => {
                    event(
                        &status,
                        &mut model,
                        InspectionItem::Characteristic(Characteristic {
                            service_start: 1,
                            declaration: 3,
                            handle: 3,
                            properties: 2,
                            uuid: Uuid::from_wire(&[0, 0x2A]).checked()?,
                        }),
                    );
                }
                2 => model.state_mut().inspection.omitted = u32::MAX,
                _ => {}
            }
            end(&status, &mut model, case != 3);
            complete(&status, &mut model, case == 4);
            check_eq!(levels(&status, &model), [false, true, true]);
        }
        Ok(())
    }

    /// Post-completion corruption of timing, peer, link, MTU or stages removes green eligibility.
    ///
    /// # Errors
    /// Returns an error for green for a mismatched peer, missing link, reversed time or absent stage.
    #[test]
    fn clean_green_requires_matching_peer_link_timestamps_and_all_stages() -> Result<(), String> {
        for case in 0_u8..7 {
            let status = Status::new();
            let mut model = start(&status)?;
            inventory(&status, &mut model)?;
            end(&status, &mut model, true);
            complete(&status, &mut model, false);
            match case {
                0 => model.state_mut().inspection.ended_at_ms = None,
                1 => model.state_mut().inspection.ended_at_ms = Some(19),
                2 => model.state_mut().inspection.cleanup_complete = false,
                3 => model.state_mut().inspection.link = None,
                4 => model.state_mut().inspection.link.as_mut().checked()?.att_mtu = None,
                5 => model.state_mut().selected = 10,
                _ => *model.state_mut().inspection.stages.first_mut().checked()? = false,
            }
            check_eq!(levels(&status, &model), [false, false, true]);
        }
        Ok(())
    }

    /// Only link evidence inside the inspection with an admitted MTU qualifies for green.
    ///
    /// # Errors
    /// Returns an error for false green or a lost valid endpoint.
    #[test]
    fn green_checks_link_window_and_mtu_at_both_boundaries() -> Result<(), String> {
        let status = Status::new();
        let mut model = paused_identity(&status)?;
        for (at, mtu, valid) in [
            (25, 22, false),
            (25, 518, false),
            (25, u16::MAX, false),
            (19, 23, false),
            (51, 23, false),
            (20, 23, true),
            (50, 517, true),
        ] {
            let link = model.state_mut().inspection.link.as_mut().checked()?;
            link.connected_at_ms = at;
            link.att_mtu = Some(mtu);
            check_eq!(levels(&status, &model), [valid, false, true], "at={at}, mtu={mtu}");
        }
        Ok(())
    }

    /// Invalid link updates fail admission, and revising the same peer cannot hide an earlier bad MTU.
    ///
    /// # Errors
    /// Returns an error if a stale update latches or a bad current update replaces admitted evidence.
    #[test]
    fn link_update_rejects_bad_mtu_and_retains_previous_observation() -> Result<(), String> {
        let status = Status::new();
        let mut model = start(&status)?;
        inventory(&status, &mut model)?;
        let link = model.state().inspection.link.checked()?;
        let item = InspectionItem::Link(LinkInfo {
            att_mtu: Some(0),
            ..link
        });
        status.event(&mut model, Event::Item { revision: 1, item });
        check_eq!(status.fault_latch(), FaultLatch::EMPTY);
        event(&status, &mut model, item);
        check_eq!(model.state().inspection.link, Some(link));
        check_eq!(model.state().inspection.malformed, 1);
        event(&status, &mut model, InspectionItem::Link(link));
        end(&status, &mut model, true);
        complete(&status, &mut model, false);
        check_eq!(levels(&status, &model), [false, true, true]);
        check!(status.fault_latch().contains(Fault::Probe));
        Ok(())
    }

    /// New fault evidence relatches despite saturated lifetime counters; activity never clears it.
    ///
    /// # Errors
    /// Returns an error for a lost fault or a spurious relatch from a saturated lifetime counter.
    #[test]
    fn faults_win_every_activity_update_even_after_diagnostic_counters_saturate() -> Result<(), String> {
        for fault in [
            Fault::Probe,
            Fault::Scan,
            Fault::Capacity,
            Fault::Storage,
            Fault::Usb,
            Fault::Encoder,
            Fault::Timing,
            Fault::Watchdog,
            Fault::Advertisement,
        ] {
            let status = Status::new();
            let mut model = Probe::new();
            model.state_mut().phase = RadioPhase::Scanning;
            model.state_mut().dropped_reports = u32::MAX;
            model.state_mut().malformed_reports = u32::MAX;
            // Lifetime counters alone do not relatch after a clear.
            check_eq!(
                status
                    .input(&mut model, Input::Recover, 10)
                    .map(|request| request.action),
                Some(Action::Scan(true))
            );
            status.record(fault);
            check_eq!(levels(&status, &model), [false, true, true]);
            check_eq!(
                status
                    .input(&mut model, Input::Recover, 11)
                    .map(|request| request.action),
                Some(Action::Scan(true))
            );
            check_eq!(levels(&status, &model), [true, true, false]);
            status.record(fault);
            status.record(fault);
            check_eq!(
                status.levels(999, false),
                [matches!(fault, Fault::Scan | Fault::Advertisement), true, true]
            );
        }
        Ok(())
    }

    /// Concurrent activity publication cannot overwrite scan faults recorded after recovery.
    ///
    /// # Errors
    /// Returns an error for a thread failure, changed barrier role or lost fault after concurrent activity updates.
    #[test]
    fn concurrent_activity_publication_never_loses_a_fault_after_recovery() -> Result<(), String> {
        let status = Arc::new(Status::new());
        let barrier = Arc::new(Barrier::new(2));
        let other = Arc::clone(&status);
        let sync = Arc::clone(&barrier);
        let worker = thread::spawn(move || {
            let leader = sync.wait().is_leader();
            for _ in 0_usize..10_000 {
                other.record(Fault::Scan);
            }
            leader
        });
        let mut model = Probe::new();
        check_eq!(
            status
                .input(&mut model, Input::Recover, 0)
                .map(|request| request.action),
            Some(Action::Scan(true))
        );
        let leader = barrier.wait().is_leader();
        for _ in 0_usize..10_000 {
            status.publish(&model, &cap::CaptureUi::new());
        }
        check!(worker.join().checked()? != leader);
        check_eq!(status.levels(0, false), [false, true, true]);
        Ok(())
    }

    /// Missing optional encoder and invalidated USB sessions are neutral; established-device failures latch.
    ///
    /// # Errors
    /// Returns an error for a false fault on absence or a missing latch after an established connection fails.
    #[test]
    fn optional_encoder_and_normal_usb_reset_are_neutral_but_actual_failures_latch() -> Result<(), String> {
        let status = Status::new();
        let model = Probe::new();
        status.encoder_failed(false);
        status.usb_failed(false);
        check_eq!(levels(&status, &model), [true, true, false]);
        status.encoder_failed(true);
        check_eq!(status.levels(0, false), [false, true, true]);
        let usb_status = Status::new();
        usb_status.usb_failed(true);
        check_eq!(usb_status.levels(0, false), [false, true, true]);
        Ok(())
    }

    /// Blink phases use elapsed milliseconds without overflow; fatal red overrides recovery and activity.
    ///
    /// # Errors
    /// Returns an error for an incorrect elapsed-time blink phase or missed terminal override.
    #[test]
    fn blinking_uses_elapsed_milliseconds_and_fatal_fault_overrides_recovery() -> Result<(), String> {
        let status = Status::new();
        for (now, blue_high) in [
            (0, false),
            (499, false),
            (500, true),
            (999, true),
            (1000, false),
            (1_000_500, true),
        ] {
            check_eq!(status.levels(now, false), [true, true, blue_high]);
        }
        let mut model = Probe::new();
        check_eq!(
            status
                .input(&mut model, Input::Recover, 0)
                .map(|request| request.action),
            Some(Action::Scan(true))
        );
        for (now, red_high) in [(0, false), (124, false), (125, true), (249, true), (250, false)] {
            check_eq!(status.levels(now, true), [red_high, true, true]);
        }
        model.state_mut().phase = RadioPhase::Fault;
        check_eq!(levels(&status, &model), [false, true, true]);
        check_eq!(status.levels(125, false), [true, true, true]);
        // No multiplication, deadline addition or stateful catch-up can overflow.
        check_eq!(Status::new().levels(u64::MAX, false), [true, true, true]);
        Ok(())
    }

    /// Only malformed owner replies for the active identity latch immediately, even when hidden.
    ///
    /// # Errors
    /// Returns an error if a stale reply latches or a bad current reply releases the request.
    #[test]
    fn wrong_completion_kind_is_red_but_preserves_the_owner() -> Result<(), String> {
        for hidden in [true, false] {
            let status = Status::new();
            let mut ui = cap::CaptureUi::new();
            let context = cap::Context {
                save: cap::SaveAvailability::NoPeer,
                revision: 1,
            };
            let Some(cap::Action::Refresh { id }) = status.capture_input(&mut ui, cap::Input::XHold, 0, context) else {
                return Err("missing refresh".into());
            };
            if hidden {
                check_eq!(status.capture_input(&mut ui, cap::Input::Back, 1, context), None);
            }
            status.capture_complete(&mut ui, id.strict_add(1), &cap::Completion::reset());
            check_eq!(status.fault_latch(), FaultLatch::EMPTY);
            status.capture_complete(&mut ui, id, &cap::Completion::reset());
            check_eq!(ui.pending(), Some(id));
            check!(status.fault_latch().contains(Fault::Storage));
            status.capture_complete(&mut ui, id, &cap::Completion::listed([cap::Slot::Empty; 4], [None; 4]));
            check_eq!(ui.pending(), None);
            check!(status.fault_latch().contains(Fault::Storage));
        }
        Ok(())
    }

    /// Pending capture work is magenta and saved browsing amber, even after a clean live inspection.
    ///
    /// # Errors
    /// Returns an error for saved evidence mistaken for live inspection success or a mismatched request.
    #[test]
    fn capture_activity_and_saved_browsing_never_present_saved_evidence_as_live_success() -> Result<(), String> {
        let status = Status::new();
        let mut model = start(&status)?;
        inventory(&status, &mut model)?;
        end(&status, &mut model, true);
        complete(&status, &mut model, false);
        let mut ui = cap::CaptureUi::new();
        let context = cap::Context {
            save: cap::SaveAvailability::Ready,
            revision: model.state().request.revision,
        };
        let Some(cap::Action::Refresh { id }) = status.capture_input(&mut ui, cap::Input::XHold, 50, context) else {
            return Err("missing expected capture request".into());
        };
        status.publish(&model, &ui);
        check_eq!(status.levels(0, false), [false, true, false]);
        status.capture_complete(
            &mut ui,
            id,
            &cap::Completion::listed([cap::Slot::Saved { generation: 1 }; 4], [None; 4]),
        );
        let Some(cap::Action::Load { id: load_id, slot: 0 }) =
            status.capture_input(&mut ui, cap::Input::Click, 60, context)
        else {
            return Err("missing expected capture request".into());
        };
        status.capture_complete(&mut ui, load_id, &cap::Completion::loaded(3));
        status.publish(&model, &ui);
        check_eq!(status.levels(0, false), [false, false, true]);
        Ok(())
    }

    /// Ordinary confirmation expiry neither adds Storage nor clears an existing fault, including protected-slot Reset.
    ///
    /// # Errors
    /// Returns an error for a changed latch at consent expiry or an unauthorized storage operation.
    #[test]
    fn confirmation_expiry_keeps_the_existing_latch_without_a_storage_failure() -> Result<(), String> {
        for slot in [
            cap::Slot::Saved { generation: 1 },
            cap::Slot::SavedBlocked { generation: 1 },
        ] {
            for prior in [None, Some(Fault::Watchdog), Some(Fault::Storage)] {
                for click in [false, true] {
                    let status = Status::new();
                    let mut ui = cap::CaptureUi::new();
                    let context = cap::Context {
                        save: cap::SaveAvailability::Ready,
                        revision: 1,
                    };
                    let Some(cap::Action::Refresh { id }) =
                        status.capture_input(&mut ui, cap::Input::XHold, 0, context)
                    else {
                        return Err("missing expected capture request".into());
                    };
                    status.capture_complete(&mut ui, id, &cap::Completion::listed([slot; 4], [None; 4]));
                    if let Some(fault) = prior {
                        status.record(fault);
                    }
                    let before = status.fault_latch();
                    check!(status.capture_input(&mut ui, cap::Input::XShort, 10, context).is_none());
                    let action = if click {
                        status.capture_input(&mut ui, cap::Input::Click, 10_010, context)
                    } else {
                        status.capture_tick(&mut ui, 10_010)
                    };
                    check_eq!(action, None);
                    check_eq!(ui.pending(), None);
                    status.publish(&Probe::new(), &ui);
                    check_eq!(status.fault_latch(), before);
                    if before == FaultLatch::EMPTY {
                        check!(status.levels(0, false) != [false, true, true]);
                    }
                    check!(
                        status
                            .capture_input(&mut ui, cap::Input::Back, 10_011, context)
                            .is_none()
                    );
                    check!(
                        status
                            .capture_input(&mut ui, cap::Input::XShort, 10_012, context)
                            .is_none()
                    );
                    check_eq!(status.capture_tick(&mut ui, 10_011), None);
                    check!(
                        status.fault_latch().contains(Fault::Storage),
                        "clock reversal is still a fault"
                    );
                }
            }
        }
        Ok(())
    }

    /// Every UI error maps to the explicit storage policy. A neutral refusal must not clear scan red.
    ///
    /// # Errors
    /// Returns an error for an unreported failure, false alarm or overwritten first cause.
    #[test]
    fn each_capture_disposition_respects_scan_fault_priority() -> Result<(), String> {
        use cap::UiError;
        for (error, fault) in [
            (UiError::Busy, false),
            (UiError::NoPeer, false),
            (UiError::Empty, false),
            (UiError::ConfirmationExpired, false),
            (UiError::Storage, true),
            (UiError::Timeout, true),
            (UiError::Clock, true),
            (UiError::Exhausted, true),
            (UiError::Changed, true),
            (UiError::Unavailable, true),
            (UiError::Unsupported, true),
            (UiError::Corrupt, true),
        ] {
            let status = Status::new();
            status.record(Fault::Scan);
            status.capture_error(error);
            check_eq!(status.fault_latch().first(), Some(Fault::Scan));
            check_eq!(status.fault_latch().contains(Fault::Storage), fault, "{error:?}");
            check_eq!(status.levels(500, false), [!fault, true, true], "{error:?}");
        }
        Ok(())
    }

    /// Capture timeout or a failed hidden request still latches red after leaving its screen.
    ///
    /// # Errors
    /// Returns an error for a lost failure after navigation or a stale completion changing the latch.
    #[test]
    fn capture_failure_and_timeout_survive_back_and_hidden_completion() -> Result<(), String> {
        for timeout in [false, true] {
            let status = Status::new();
            let mut ui = cap::CaptureUi::new();
            let context = cap::Context {
                save: cap::SaveAvailability::Ready,
                revision: 1,
            };
            let Some(cap::Action::Refresh { id }) = status.capture_input(&mut ui, cap::Input::XHold, 0, context) else {
                return Err("missing expected capture request".into());
            };
            if timeout {
                check!(status.capture_tick(&mut ui, 30_000).is_none());
            } else {
                check!(status.capture_input(&mut ui, cap::Input::Back, 1, context).is_none());
                status.capture_complete(&mut ui, id, &cap::Completion::failed(cap::UiError::Storage));
            }
            status.publish(&Probe::new(), &ui);
            check_eq!(status.levels(0, false), [false, true, true]);
        }
        Ok(())
    }

    /// Leaving the busy screen cannot turn an overdue storage owner into permanent purple.
    /// Acknowledgement clears old evidence without allowing another write or hiding a later failure.
    ///
    /// # Errors
    /// Returns an error on an early, missing or repeatedly latched deadline or lost fault.
    #[test]
    fn hidden_deadline_fires_once_and_y_preserves_the_owner() -> Result<(), String> {
        for leave in [cap::Input::Back, cap::Input::Recover, cap::Input::XHold] {
            for now in [9, 30_010] {
                let status = Status::new();
                let mut model = Probe::new();
                let mut ui = cap::CaptureUi::new();
                let context = cap::Context {
                    save: cap::SaveAvailability::Ready,
                    revision: 1,
                };
                let Some(cap::Action::Refresh { id }) = status.capture_input(&mut ui, cap::Input::XHold, 10, context)
                else {
                    return Err("missing refresh".into());
                };
                if let Some(action) = status.capture_input(&mut ui, leave, 11, context) {
                    check_eq!(action, cap::Action::Recover);
                    check!(status.input(&mut model, Input::Recover, 11).is_some());
                }
                check_eq!(status.capture_tick(&mut ui, 30_009), None);
                let screen = ui.screen();
                status.publish(&model, &ui);
                check_eq!(status.levels(0, false), [false, true, false]);
                check_eq!(status.capture_tick(&mut ui, now), None);
                status.publish(&model, &ui);
                check_eq!(status.levels(0, false), [false, true, true], "{leave:?}, {now}");
                check_eq!(ui.pending(), Some(id));
                if leave != cap::Input::XHold {
                    check_eq!(ui.screen(), screen);
                }
                check_eq!(
                    status.capture_input(&mut ui, cap::Input::Recover, 30_011, context),
                    Some(cap::Action::Recover)
                );
                check!(status.input(&mut model, Input::Recover, 30_011).is_some());
                check_eq!(status.capture_tick(&mut ui, 40_000), None);
                status.publish(&model, &ui);
                check_eq!(status.levels(0, false), [false, true, false]);
                check_eq!(status.capture_input(&mut ui, cap::Input::XHold, 40_001, context), None);
                check_eq!(ui.pending(), Some(id));
                status.capture_complete(&mut ui, id, &cap::Completion::failed(cap::UiError::Storage));
                check_eq!(ui.pending(), None);
                check!(status.fault_latch().contains(Fault::Storage));
            }
        }
        Ok(())
    }

    /// The directory owner can report damage after recovery without navigating back to slots.
    ///
    /// # Errors
    /// Returns an error on a lost hidden fault or a stale directory taking over the screen.
    #[test]
    fn hidden_directory_fault_is_new_evidence_after_y() -> Result<(), String> {
        let status = Status::new();
        let mut model = Probe::new();
        let mut ui = cap::CaptureUi::new();
        let context = cap::Context {
            save: cap::SaveAvailability::Ready,
            revision: 1,
        };
        let Some(cap::Action::Refresh { id }) = status.capture_input(&mut ui, cap::Input::XHold, 10, context) else {
            return Err("missing refresh".into());
        };
        check_eq!(
            status.capture_input(&mut ui, cap::Input::Recover, 11, context),
            Some(cap::Action::Recover)
        );
        check!(status.input(&mut model, Input::Recover, 11).is_some());
        status.capture_complete(
            &mut ui,
            id,
            &cap::Completion::listed(
                [cap::Slot::Empty, cap::Slot::Empty, cap::Slot::Empty, cap::Slot::Corrupt],
                [None; 4],
            ),
        );
        check_eq!(ui.pending(), None);
        check_eq!(ui.screen(), cap::Screen::Live);
        check!(status.fault_latch().contains(Fault::Storage));
        Ok(())
    }

    /// All four real operation timeouts retain their fence and red fault through stale and then matching completion.
    ///
    /// # Errors
    /// Returns an error for overlapping storage work or loss of the timeout after late completion.
    #[test]
    fn operation_timeouts_cannot_overlap_or_clear_fault_on_late_success() -> Result<(), String> {
        for operation in [
            cap::Operation::Refresh,
            cap::Operation::Load,
            cap::Operation::Save,
            cap::Operation::Reset,
        ] {
            let status = Status::new();
            let mut ui = cap::CaptureUi::new();
            let context = cap::Context {
                save: cap::SaveAvailability::Ready,
                revision: 1,
            };
            let Some(cap::Action::Refresh { id }) = status.capture_input(&mut ui, cap::Input::XHold, 0, context) else {
                return Err("missing expected capture request".into());
            };
            status.capture_complete(
                &mut ui,
                id,
                &cap::Completion::listed(
                    [if operation == cap::Operation::Reset {
                        cap::Slot::SavedBlocked { generation: 1 }
                    } else {
                        cap::Slot::Saved { generation: 1 }
                    }; 4],
                    [None; 4],
                ),
            );
            let action = match operation {
                cap::Operation::Refresh => status.capture_input(&mut ui, cap::Input::XHold, 10, context),
                cap::Operation::Load => status.capture_input(&mut ui, cap::Input::Click, 10, context),
                cap::Operation::Save | cap::Operation::Reset => {
                    check!(status.capture_input(&mut ui, cap::Input::XShort, 9, context).is_none());
                    status.capture_input(&mut ui, cap::Input::Click, 10, context)
                }
            };
            check!(action.is_some());
            let operation_id = ui.pending().checked()?;
            check!(status.capture_tick(&mut ui, 30_010).is_none());
            check_eq!(ui.screen(), cap::Screen::Error(cap::UiError::Timeout));
            check_eq!(status.capture_input(&mut ui, cap::Input::Click, 30_011, context), None);
            check_eq!(ui.pending(), Some(operation_id));
            let completion = match operation {
                cap::Operation::Refresh => cap::Completion::listed([cap::Slot::Empty; 4], [None; 4]),
                cap::Operation::Load => cap::Completion::loaded(1),
                cap::Operation::Save => {
                    cap::Completion::saved(
                        2,
                        names::SavedIdentity {
                            peer: Peer {
                                address: [1; 6],
                                random: true,
                            },
                            name: Payload::new(b"Saved"),
                        },
                    )
                }
                cap::Operation::Reset => cap::Completion::reset(),
            };
            status.capture_complete(&mut ui, operation_id + 1, &completion);
            check_eq!(ui.pending(), Some(operation_id));
            status.capture_complete(&mut ui, operation_id, &completion);
            check_eq!(ui.pending(), None);
            check_eq!(ui.screen(), cap::Screen::Error(cap::UiError::Timeout));
            status.publish(&Probe::new(), &ui);
            check!(status.fault_latch().contains(Fault::Storage));
            check_eq!(status.levels(0, false), [false, true, true]);
        }
        Ok(())
    }

    /// Empty/saved slots and expected admission rejections are neutral; damaged/unavailable slots latch red.
    ///
    /// # Errors
    /// Returns an error for a false alarm for an empty slot or a missed fault on damaged evidence.
    #[test]
    fn empty_slots_and_admission_guards_are_neutral_corrupt_or_unknown_slots_are_red() -> Result<(), String> {
        for (slot, red) in [
            (cap::Slot::Empty, false),
            (cap::Slot::Saved { generation: 1 }, false),
            (cap::Slot::Corrupt, true),
            (cap::Slot::Unsupported, true),
            (cap::Slot::Unavailable, true),
            (cap::Slot::SavedBlocked { generation: 1 }, true),
        ] {
            let status = Status::new();
            let mut ui = cap::CaptureUi::new();
            let ctx = cap::Context {
                save: cap::SaveAvailability::NoPeer,
                revision: 1,
            };
            let Some(cap::Action::Refresh { id }) = status.capture_input(&mut ui, cap::Input::XHold, 0, ctx) else {
                return Err("missing expected capture request".into());
            };
            status.capture_complete(&mut ui, id, &cap::Completion::listed([slot; 4], [None; 4]));
            status.publish(&Probe::new(), &ui);
            check_eq!(
                status.levels(0, false),
                if red { [false, true, true] } else { [true, true, false] }
            );
        }
        let status = Status::new();
        for error in [cap::UiError::Empty, cap::UiError::NoPeer, cap::UiError::Busy] {
            status.capture_error(error);
        }
        check_eq!(status.levels(0, false), [true, true, false]);
        Ok(())
    }

    /// A later valid advertisement cannot erase fault evidence from a malformed earlier packet.
    ///
    /// # Errors
    /// Returns an error if valid replacement data clears the original malformed packet fault.
    #[test]
    fn malformed_advertisement_is_latched_even_if_a_valid_packet_immediately_replaces_it() -> Result<(), String> {
        let status = Status::new();
        let mut model = Probe::new();
        for bytes in [&[3, 1][..], &[2, 1, 2][..]] {
            status.event(
                &mut model,
                Event::Report {
                    revision: 1,
                    report: Advertisement::new(
                        Peer {
                            address: [1; 6],
                            random: false,
                        },
                        ReportKind::Connectable,
                        -40,
                        bytes,
                        10,
                    ),
                },
            );
        }
        check_eq!(levels(&status, &model), [false, true, true]);
        Ok(())
    }

    /// Exercises the one real callback queue with an active scan, malformed payload and stop.
    ///
    /// # Errors
    /// Returns an error for lost generation, lost error context or post-stop publication.
    fn report_callback() -> Result<(), String> {
        use bt_hci::FromHciBytes as _;
        use bt_hci::param::LeAdvReports;
        use trouble_host::prelude::EventHandler as _;

        use super::reports::Reports;

        let sink = Reports::new();
        let data = [1, 0, 1, 1, 2, 3, 4, 5, 6, 3, 2, 1, 6, 0x9E];
        sink.on_adv_report_data(LeAdvReports::from_hci_bytes_complete(&data).checked()?);
        check!(bridge::REPORTS.is_empty());
        sink.set_revision(Some(14));
        sink.on_adv_report_data(LeAdvReports::from_hci_bytes_complete(&data).checked()?);
        check!(
            matches!(bridge::REPORTS.try_receive(), Ok(ScanReport {revision: 14,report}) if report.data.as_slice() == [2,1,6])
        );
        sink.on_adv_report_data(LeAdvReports::from_hci_bytes_complete(&[1, 0]).checked()?);
        let counters = bridge::SCAN_DIAGNOSTICS.lock(|cell| cell.get());
        check_eq!(counters.total, 1);
        check_eq!(counters.last.checked()?.revision, 14);
        check_eq!(bridge::STATUS.error_latch(), ErrorLatch::ScanOnly);
        sink.set_revision(None);
        sink.on_adv_report_data(LeAdvReports::from_hci_bytes_complete(&data).checked()?);
        check!(bridge::REPORTS.is_empty());
        Ok(())
    }

    /// Actual 32-entry channel overflow relatches after recovery even when its drop counter is saturated.
    ///
    /// # Errors
    /// Returns an error for incorrect queue capacity, wrapped counters or failure to relatch after recovery.
    #[test]
    fn actual_report_channel_overflow_relatches_after_clear_with_a_saturated_counter() -> Result<(), String> {
        use core::sync::atomic::Ordering;
        check_eq!(bridge::REPORTS.capacity(), 32);
        check!(size_of::<ScanReport>() < size_of::<Event>());
        let report = ScanReport {
            revision: 1,
            report: Advertisement::new(
                Peer {
                    address: [7; 6],
                    random: true,
                },
                ReportKind::Connectable,
                -50,
                &[2, 1, 2],
                1,
            ),
        };
        let mut model = Probe::new();
        while bridge::REPORTS.try_receive().is_ok() {}
        report_callback()?;
        check_eq!(
            bridge::STATUS
                .input(&mut model, Input::Recover, 0)
                .map(|request| request.action),
            Some(Action::Scan(true))
        );
        bridge::DROPPED_REPORTS.store(u32::MAX, Ordering::Relaxed);
        for _ in 0_usize..32 {
            bridge::emit_report(report);
        }
        check_eq!(bridge::STATUS.levels(0, false), [true, true, false]);
        bridge::emit_report(report);
        check_eq!(bridge::STATUS.levels(0, false), [false, true, true]);
        check_eq!(bridge::DROPPED_REPORTS.load(Ordering::Relaxed), u32::MAX);
        check_eq!(
            bridge::STATUS
                .input(&mut model, Input::Recover, 1)
                .map(|request| request.action),
            Some(Action::Scan(true))
        );
        check_eq!(bridge::STATUS.levels(0, false), [true, true, false]);
        bridge::emit_report(report);
        check_eq!(bridge::STATUS.levels(0, false), [false, true, true]);
        while bridge::REPORTS.try_receive().is_ok() {}
        Ok(())
    }

    /// Stale peer rejection latches red, while exhausted request generations force fatal blinking.
    ///
    /// # Errors
    /// Returns an error for unqualified inspection or missing fatal indication on revision exhaustion.
    #[test]
    fn idle_stale_peer_rejection_latches_and_request_exhaustion_remains_fatal() -> Result<(), String> {
        let status = Status::new();
        let mut model = start(&status)?;
        model.state_mut().phase = RadioPhase::Paused;
        check!(status.input(&mut model, Input::Click, 30_011).is_none());
        check_eq!(levels(&status, &model), [false, true, true]);
        model.state_mut().request.revision = u32::MAX;
        check!(status.input(&mut model, Input::Recover, 31_000).is_none());
        check_eq!(levels(&status, &model), [false, true, true]);
        check_eq!(status.levels(125, false), [true, true, true]);
        Ok(())
    }

    /// Recovery preserves a pending storage fence; only its matching late failure adds new fault evidence.
    ///
    /// # Errors
    /// Returns an error for fault admission under the wrong completion generation.
    #[test]
    fn late_storage_failure_after_recovery_is_new_evidence_but_stale_reply_is_ignored() -> Result<(), String> {
        let status = Status::new();
        let mut model = Probe::new();
        let mut ui = cap::CaptureUi::new();
        let context = cap::Context {
            save: cap::SaveAvailability::Ready,
            revision: 1,
        };
        let Some(cap::Action::Refresh { id }) = status.capture_input(&mut ui, cap::Input::XHold, 0, context) else {
            return Err("missing expected capture request".into());
        };
        check_eq!(
            status.capture_input(&mut ui, cap::Input::Recover, 1, context),
            Some(cap::Action::Recover)
        );
        check_eq!(
            status
                .input(&mut model, Input::Recover, 1)
                .map(|request| request.action),
            Some(Action::Scan(true))
        );
        status.capture_complete(&mut ui, id + 1, &cap::Completion::failed(cap::UiError::Storage));
        status.publish(&model, &ui);
        check_eq!(
            status.levels(0, false),
            [false, true, false],
            "pending operation keeps its ownership fence"
        );
        status.capture_complete(&mut ui, id, &cap::Completion::failed(cap::UiError::Storage));
        status.publish(&model, &ui);
        check_eq!(status.levels(0, false), [false, true, true]);
        Ok(())
    }

    /// The first fault and all nine source bits survive repeated publication until explicit recovery.
    ///
    /// # Errors
    /// Returns an error for a lost source bit, changed first cause or failed recovery.
    #[test]
    fn latch_retains_first_and_all_sources_until_recovery() -> Result<(), String> {
        for first in Fault::ALL {
            let status = Status::new();
            let mut model = Probe::new();
            status.record(first);
            for fault in Fault::ALL {
                status.record(fault);
                status.record(fault);
                status.publish(&model, &cap::CaptureUi::new());
                check_eq!(status.fault_latch().first(), Some(first));
                check!(status.fault_latch().contains(fault));
            }
            check_eq!(status.fault_latch().bits(), 0x1FF);
            check_eq!(
                status
                    .input(&mut model, Input::Recover, 100)
                    .map(|request| request.action),
                Some(Action::Scan(true))
            );
            check_eq!(status.fault_latch(), FaultLatch::EMPTY);
            status.record(Fault::Usb);
            status.publish(&model, &cap::CaptureUi::new());
            check_eq!(status.fault_latch().first(), Some(Fault::Usb));
            check_eq!(status.fault_latch().bits(), Fault::Usb.bit());
        }
        Ok(())
    }

    /// Concurrent writers conserve every fault bit and retain one stable first cause through later faults.
    ///
    /// # Errors
    /// Returns an error for a worker failure, missing fault bit or changed first cause during concurrent updates.
    #[test]
    fn concurrent_sources_and_activity_cannot_lose_latched_bits_or_first_cause() -> Result<(), String> {
        let status = Status::new();
        thread::scope(|scope| {
            let writers = Fault::ALL.map(|fault| {
                let writer_status = &status;
                scope.spawn(move || {
                    for _ in 0_usize..1000 {
                        writer_status.record(fault);
                    }
                })
            });
            let publisher = scope.spawn(|| {
                for _ in 0_usize..1000 {
                    status.publish(&Probe::new(), &cap::CaptureUi::new());
                }
            });
            for writer in writers {
                writer.join().checked()?;
            }
            publisher.join().checked()?;
            Ok::<(), String>(())
        })?;
        let latch = status.fault_latch();
        check_eq!(latch.bits(), 0x1FF);
        check!(latch.contains(latch.first().checked()?));
        let first = latch.first();
        for fault in Fault::ALL {
            status.record(fault);
        }
        check_eq!(status.fault_latch().first(), first);
        Ok(())
    }
}
