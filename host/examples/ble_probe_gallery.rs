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
#![deny(unsafe_code)]
//! Synthetic BLE probe evidence: `cargo run --locked --example ble_probe_gallery -- <output-dir>`.
//! Converts RGB565 framebuffer bytes to PPM; no radio or hardware is accessed.
use core::{iter, str};
use std::env;
use std::fs::{File, create_dir_all};
use std::io::{BufWriter, Write as _};

use dashboard_config::Color;
use dashboard_core::ble::canyonero::{
    CleanupOutcome,
    DecodeError,
    Fault as IdentityFault,
    Reason,
    Stage,
    TransportDomain,
    TransportFault,
};
use dashboard_core::health::reset::{BootEvidence, RecoveryCause, ResetRecord, ResetStage};
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod fixture_checks;
use std::path::Path;

use dashboard_core::discovery::{
    Action,
    Advertisement,
    Catalog,
    Characteristic,
    ConnectionFailureContext,
    Descriptor,
    Event,
    FailureReason,
    FailureStage,
    Fault,
    FaultLatch,
    InfoValue,
    Input,
    InspectionFailure,
    InspectionItem,
    LinkInfo,
    MemoryUse,
    Payload,
    Peer,
    Probe,
    ProbeDiagnostics,
    ProbeError,
    RadioPhase,
    ReadResult,
    RejectedDeclaration,
    ReportKind,
    ScanErrorKind,
    ScanFailure,
    Screen,
    Service,
    Uuid,
    capture,
    capture_ui,
    collection,
    identity,
    names,
    page_count,
    render,
    render_saved,
    render_slots,
    saved_page_count,
};
use dashboard_core::display::St7789Renderer;
use dashboard_core::display::telemetry::FrameRate;
use dashboard_host_validation::AlignedFrame;

use self::fixture_checks::{Checked as _, check, check_eq};
/// Renders live `probe` at synthetic 12400ms and writes stem `name` with .ppm suffix under `dir`.
///
/// # Errors
/// Returns fixture, rendering or file errors. Earlier images may already exist.
fn save(
    dir: &Path,
    name: &str,
    probe: &Probe,
) -> Result<(), String> {
    save_at(dir, name, probe, 12_400)?;
    Ok(())
}
/// Renders synthetic `probe` at boot-relative `at_ms`, writing `name`.ppm under `dir`.
///
/// # Errors
/// Returns fixture, rendering or file errors. Earlier images may already exist.
fn save_at(
    dir: &Path,
    name: &str,
    probe: &Probe,
    at_ms: u64,
) -> Result<(), String> {
    let mut frame = AlignedFrame::boxed();
    render(&mut St7789Renderer::new(&mut frame.0), probe, at_ms).checked()?;
    save_frame(dir, name, &frame)?;
    Ok(())
}
/// Converts all landscape RGB565 `frame` pixels to RGB888 P6 under `dir` with stem `name` and .ppm suffix.
///
/// # Errors
/// Returns create, write or flush errors. A partial replacement may remain.
fn save_frame(
    dir: &Path,
    name: &str,
    frame: &AlignedFrame,
) -> Result<(), String> {
    let mut image = BufWriter::new(File::create(dir.join(format!("{name}.ppm"))).checked()?);
    image.write_all(b"P6\n320 240\n255\n").checked()?;
    for pixel in frame.0.as_chunks::<2>().0 {
        image.write_all(&Color(u16::from_be_bytes(*pixel)).rgb888()).checked()?;
    }
    image.flush().checked()?;

    Ok(())
}
/// Renders slot `ui` with supplied synthetic `diagnostics`, writing stem `name` plus .ppm beneath `dir`.
///
/// # Errors
/// Returns fixture, rendering or file errors. Earlier images may already exist.
fn save_slots(
    dir: &Path,
    name: &str,
    ui: &capture_ui::CaptureUi,
    diagnostics: ProbeDiagnostics,
) -> Result<(), String> {
    let mut frame = AlignedFrame::boxed();
    render_slots(&mut St7789Renderer::new(&mut frame.0), ui, diagnostics).checked()?;
    save_frame(dir, name, &frame)?;
    Ok(())
}
/// Writes synthetic expiry/pending/released timeout scenes under `dir` with current-style `diagnostics`.
///
/// # Errors
/// Returns fixture, rendering or file errors. Earlier images may already exist.
fn save_timeout_scenes(
    dir: &Path,
    diagnostics: ProbeDiagnostics,
) -> Result<(), String> {
    use capture_ui::{Action, CaptureUi, Completion, Context, Input, SaveAvailability, Slot};
    let context = Context {
        save: SaveAvailability::Ready,
        revision: 1,
    };
    let identity = names::SavedIdentity {
        peer: Peer {
            address: [0xC1; 6],
            random: true,
        },
        name: Payload::new(b"SYNTHETIC SAVED DEVICE"),
    };
    for (slot, name) in [
        (Slot::Saved { generation: 1 }, "confirmation-expired-synthetic"),
        (Slot::SavedBlocked { generation: 1 }, "reset-expired-synthetic"),
    ] {
        let mut ui = CaptureUi::new();
        let Some(Action::Refresh { id }) = ui.input(Input::XHold, 0, context) else {
            return Err("unexpected capture action during initial listing".into());
        };
        check!(ui.complete(id, Completion::listed([slot; 4], [Some(identity); 4])));
        check_eq!(ui.input(Input::XShort, 10, context), None);
        check_eq!(ui.tick(10_010), None);
        save_slots(dir, name, &ui, diagnostics)?;
        if matches!(slot, Slot::Saved { generation: _ }) {
            check_eq!(ui.input(Input::Back, 10_011, context), None);
            check_eq!(ui.input(Input::XShort, 10_012, context), None);
            let Some(Action::Save {
                id: save_id,
                slot: _,
                revision: _,
                overwrite: _,
            }) = ui.input(Input::Click, 10_013, context)
            else {
                return Err("unexpected capture action during overwrite".into());
            };
            check_eq!(ui.tick(40_013), None);
            save_slots(dir, "slot-timeout-pending-synthetic", &ui, diagnostics)?;
            check!(ui.complete(save_id, Completion::saved(2, identity)));
            save_slots(dir, "slot-timeout-finished-synthetic", &ui, diagnostics)?;
        }
    }
    Ok(())
}

/// Applies synthetic identity `update` through `probe`'s real revision-qualified event path.
///
/// # Errors
/// Returns rejected evidence or an inconsistent synthetic state.
fn identity_update(
    probe: &mut Probe,
    update: identity::Update,
) -> Result<(), String> {
    let malformed = probe.state().inspection.malformed;
    probe.event(Event::Item {
        revision: probe.state().request.revision,
        item: InspectionItem::Identity(update),
    });
    check_eq!(probe.state().inspection.malformed, malformed);
    Ok(())
}

/// Returns a synthetic explicitly inspected peer with fresh readable vendor declarations.
///
/// `diagnostics` is fabricated display telemetry; all four inventory stages are complete.
///
/// # Errors
/// Returns rejected evidence or an inconsistent synthetic state.
fn identity_probe(diagnostics: ProbeDiagnostics) -> Result<Probe, String> {
    let mut probe = Probe::new();
    probe.state_mut().identity_mode = true;
    probe.state_mut().diagnostics = diagnostics;
    probe.state_mut().encoder_connected = true;
    probe.state_mut().radio_bus_hz = Some(2_500_000);
    probe.state_mut().catalog.observe(Advertisement::new(
        Peer {
            address: [0xC0, 0, 0, 0, 0, 0x99],
            random: true,
        },
        ReportKind::Connectable,
        -55,
        b"\x02\x01\x06\x0e\x09SYNTHETIC NGM",
        10_000,
    ));
    check!(matches!(
        probe.input(Input::Click, 12_000).map(|request| request.action),
        Some(Action::Inspect(_))
    ));
    probe.state_mut().phase = RadioPhase::Paused;
    probe.state_mut().inspection.accept(InspectionItem::Service(Service {
        start: 1,
        end: 30,
        uuid: Uuid::from_wire(&[0xF1, 0xFF]).checked()?,
    }));
    for (index, uuid) in identity::VENDOR_UUIDS.into_iter().enumerate() {
        probe
            .state_mut()
            .inspection
            .accept(InspectionItem::Characteristic(Characteristic {
                service_start: 1,
                declaration: vendor_handle(index)?.checked_sub(1).checked()?,
                handle: vendor_handle(index)?,
                properties: 2,
                uuid: Uuid::from_wire(&uuid.to_le_bytes()).checked()?,
            }));
    }
    probe.state_mut().inspection.stages = [true; 4];
    probe.state_mut().inspection.link = Some(LinkInfo {
        connected_at_ms: 12_005,
        connect_elapsed_ms: 5,
        interval_us: 30_000,
        latency: 0,
        supervision_timeout_us: 4_000_000,
        att_mtu: Some(247),
    });
    identity_update(&mut probe, identity::Update::Start { at_ms: 12_000 })?;
    for (index, uuid) in identity::VENDOR_UUIDS.into_iter().enumerate() {
        identity_update(
            &mut probe,
            identity::Update::Vendor(InfoValue {
                service_start: 1,
                handle: vendor_handle(index)?,
                uuid,
                result: ReadResult::Ok,
                failure: None,
                elapsed_ms: 5,
                value: Payload::new(b"Synthetic raw value"),
            }),
        )?;
    }
    Ok(probe)
}

/// Adds offered channel values to `probe`; `established` supplies actual directional limits.
///
/// # Errors
/// Returns rejected evidence or an inconsistent synthetic state.
fn identity_channel(
    probe: &mut Probe,
    established: bool,
) -> Result<(), String> {
    identity_update(
        probe,
        identity::Update::Channel(identity::ChannelParameters {
            offered_mtu: 245,
            offered_mps: 247,
            offered_credits: 1,
            local_mtu: established.then_some(245),
            local_mps: established.then_some(247),
            peer_mtu: established.then_some(512),
            peer_mps: established.then_some(247),
            local_cid: None,
            peer_cid: None,
            local_credits: None,
            peer_credits: None,
        }),
    )?;
    Ok(())
}

/// Publishes complete request submission and raw `reply` in admitted chunks to synthetic `probe`.
///
/// # Errors
/// Returns rejected evidence or an inconsistent synthetic state.
fn identity_reply(
    probe: &mut Probe,
    reply: &[u8],
) -> Result<(), String> {
    identity_channel(probe, true)?;
    identity_update(probe, identity::Update::RequestSubmitted { at_ms: 12_040 })?;
    identity_update(
        probe,
        identity::Update::Sdu {
            length: u16::try_from(reply.len()).checked()?,
        },
    )?;
    for (index, chunk) in reply.chunks(64).enumerate() {
        identity_update(
            probe,
            identity::Update::Chunk {
                offset: u16::try_from(index.checked_mul(64).checked()?).checked()?,
                bytes: Payload::new(chunk),
            },
        )?;
    }
    Ok(())
}

/// Completes synthetic `probe` cleanup, keeping the actual identity outcome separate from inventory.
///
/// # Errors
/// Returns rejected evidence or an inconsistent synthetic state.
fn identity_end(probe: &mut Probe) -> Result<(), String> {
    identity_update(
        probe,
        identity::Update::End {
            at_ms: 12_100,
            cleanup: CleanupOutcome::Clean,
        },
    )?;
    let success = probe.state().inspection.identity.as_ref().checked()?.successful();
    probe.state_mut().inspection.ended_at_ms = Some(12_100);
    probe.state_mut().inspection.cleanup_complete = true;
    probe.state_mut().inspection.disconnect_reason = Some(0x16);
    probe.state_mut().inspection.complete = success;
    probe.state_mut().failure_context.disconnect_reason = Some(0x16);
    if !success {
        probe.state_mut().error = ProbeError::Transport;
        probe.state_mut().fault_latch = FaultLatch::single(Fault::Probe);
    }
    Ok(())
}

/// Writes every live and validated saved page for synthetic `probe` under scene `name` in `dir`.
/// `at_ms` is the boot-relative capture time.
///
/// # Errors
/// Returns fixture, rendering or file errors. Earlier images may already exist.
fn identity_pages(
    dir: &Path,
    name: &str,
    probe: &mut Probe,
    at_ms: u64,
) -> Result<(), String> {
    for page in 0..page_count(probe) {
        probe.state_mut().page = page;
        save(dir, &format!("ngm-{name}-live-{page:02}-synthetic"), probe)?;
    }
    let mut bytes = [0; 8192];
    let size = capture::encode(
        probe,
        capture::BuildIdentity {
            source_digest: [0x55; 32],
            cpu_hz: 150_000_000,
            spi_hz: 37_500_000,
            profile: capture::BuildProfile::Stock,
            source_identity_available: true,
        },
        at_ms,
        &mut bytes,
    )
    .checked()?;
    let decoded = capture::decode(bytes.get(..size).checked()?).checked()?;
    let view = decoded.view();
    for page in 0..saved_page_count(&view) {
        let mut frame = AlignedFrame::boxed();
        render_saved(
            &mut St7789Renderer::new(&mut frame.0),
            &view,
            0,
            page,
            probe.state().diagnostics,
        )
        .checked()?;
        save_frame(dir, &format!("ngm-{name}-saved-{page:02}-synthetic"), &frame)?;
    }
    Ok(())
}

/// Adds complete, refused, omitted-prefix, maximal-field/counter and frozen legacy NGM QA scenes.
///
/// Writes pages to `dir` using the supplied `diagnostics` for their diagnostic displays.
/// All values are synthetic; only production model/capture/render APIs create the pages.
///
/// # Errors
/// Returns fixture, rendering or file errors. Earlier images may already exist.
fn save_identity_scenes(
    dir: &Path,
    diagnostics: ProbeDiagnostics,
) -> Result<(), String> {
    {
        let mut complete = identity_probe(diagnostics)?;
        let body = b"SYNTHETIC\nMODEL-TEST\nHW-TEST\nSERIAL-TEST\nFW";
        let mut raw = vec![0x1F, 0x91];
        raw.extend_from_slice(&u16::try_from(body.len()).checked()?.to_be_bytes());
        raw.extend_from_slice(body);
        identity_reply(&mut complete, &raw)?;
        identity_end(&mut complete)?;
        check!(complete.state().inspection.identity.as_ref().checked()?.successful());
        identity_pages(dir, "success", &mut complete, 12_200)?;
    }
    {
        let mut refused = identity_probe(diagnostics)?;
        identity_channel(&mut refused, false)?;
        identity_update(
            &mut refused,
            identity::Update::Stage {
                stage: Stage::Closing,
                at_ms: 12_050,
                fault: Some(IdentityFault {
                    stage: Stage::OpeningCoc,
                    at_ms: 12_050,
                    reason: Reason::Transport(TransportFault {
                        domain: TransportDomain::L2cap,
                        code: Some(0x0002),
                        partial_send: false,
                    }),
                }),
            },
        )?;
        identity_end(&mut refused)?;
        identity_pages(dir, "refused", &mut refused, 12_200)?;
    }
    {
        let mut truncated = identity_probe(diagnostics)?;
        identity_reply(&mut truncated, b"\x1f\x91\x00\x09v\nm\nh\ns\nf")?;
        identity_update(&mut truncated, identity::Update::Sdu { length: 1 })?;
        identity_update(
            &mut truncated,
            identity::Update::Stage {
                stage: Stage::Closing,
                at_ms: 12_060,
                fault: Some(IdentityFault {
                    stage: Stage::AwaitingInfo,
                    at_ms: 12_060,
                    reason: Reason::Protocol(DecodeError::TrailingData),
                }),
            },
        )?;
        identity_end(&mut truncated)?;
        let prefix = truncated
            .state_mut()
            .inspection
            .identity
            .as_mut()
            .checked()?
            .metadata_mut()
            .vendor_values
            .get_mut(1)
            .checked()?
            .as_mut()
            .checked()?;
        prefix.value = Payload::new(&[0xFF; 64]);
        prefix.value.truncated = true;
        identity_pages(dir, "truncated", &mut truncated, 12_200)?;
    }
    save_maximal(dir, diagnostics)?;

    save_legacy(dir, diagnostics)?;
    Ok(())
}
/// Save legacy capture pages in `dir` under synthetic `diagnostics`.
///
/// # Errors
/// Returns fixture, rendering or file errors. Earlier images may already exist.
fn save_legacy(
    dir: &Path,
    diagnostics: ProbeDiagnostics,
) -> Result<(), String> {
    for (version, text) in [
        (1_u8, include_str!("../tests/fixtures/ble-capture-v1-failure.hex")),
        (4_u8, include_str!("../tests/fixtures/ble-capture-v4-legacy.hex")),
    ] {
        let hex: String = text.split_whitespace().collect();
        let (pairs, remainder) = hex.as_bytes().as_chunks::<2>();
        check!(remainder.is_empty(), "incomplete legacy hex pair");
        let bytes = pairs
            .iter()
            .map(|pair| u8::from_str_radix(str::from_utf8(pair).checked()?, 16).checked())
            .collect::<Result<Vec<_>, String>>()?;

        let decoded = capture::decode(&bytes).checked()?;
        let view = decoded.view();
        check!(view.metadata().identity_mode.is_none());
        check!(view.metadata().identity.is_none());
        for page in 0..saved_page_count(&view) {
            let mut frame = AlignedFrame::boxed();
            render_saved(&mut St7789Renderer::new(&mut frame.0), &view, 0, page, diagnostics).checked()?;
            save_frame(dir, &format!("ngm-legacy-v{version}-saved-{page:02}-synthetic"), &frame)?;
        }
    }
    Ok(())
}
/// Applies synthetic collection `update` through `probe`'s revision-qualified event path.
///
/// # Errors
/// Returns rejected evidence or an inconsistent synthetic state.
fn collection_update(
    probe: &mut Probe,
    update: collection::Update,
) -> Result<(), String> {
    let malformed = probe.state().inspection.malformed;
    probe.event(Event::Item {
        revision: probe.state().request.revision,
        item: InspectionItem::Collection(update),
    });
    check_eq!(probe.state().inspection.malformed, malformed);
    Ok(())
}

/// Writes synthetic collector confirmation, expiry and complete raw-result scenes to `dir`.
///
/// `diagnostics`, all timings, adapter voltage and ECU reply bytes are fabricated;
/// production model, evidence admission and rendering are used without radio I/O.
///
/// # Errors
/// Returns fixture, rendering or file errors. Earlier images may already exist.
fn save_collection_scenes(
    dir: &Path,
    diagnostics: ProbeDiagnostics,
) -> Result<(), String> {
    use collection::Update;
    use dashboard_core::ble::canyonero::collection::{Command, ReadStatus, SendState, Submission};
    use dashboard_core::ble::canyonero::reads::ReadId;
    use dashboard_core::ble::canyonero::trace::{Step, Trace};

    let mut prompt = identity_probe(diagnostics)?;
    prompt.state_mut().collection_enabled = true;
    check!(prompt.input(Input::Collect, 12_010).is_none());
    check_eq!(prompt.state().screen, Screen::CollectionConfirm);
    check!(prompt.collection_confirmation().is_some());
    save(dir, "ngm-collector-confirm-synthetic", &prompt)?;
    prompt.collection_presented(prompt.collection_prompt_id().checked()?, 12_400);
    let original_request = prompt.state().request;
    prompt.expire_collection(27_010);
    check!(prompt.collection_confirmation().is_none());
    check_eq!(prompt.state().screen, Screen::CollectionConfirm);
    check!(prompt.input(Input::Click, 27_011).is_none());
    check_eq!(prompt.state().request, original_request);
    save_at(dir, "ngm-collector-expired-synthetic", &prompt, 27_011)?;

    let mut result = identity_probe(diagnostics)?;
    result.state_mut().collection_enabled = true;
    // A synthetic action labels the fabricated evidence; it never reaches a radio task.
    result.state_mut().request.action = Action::Collect(result.selected_device().checked()?.peer);
    identity_reply(&mut result, b"\x1f\x91\x00\x09v\nm\nh\ns\nf")?;
    collection_update(&mut result, Update::Start { at_ms: 12_041 })?;
    collection_update(
        &mut result,
        Update::Voltage {
            millivolts: 12_400,
            at_ms: 12_042,
        },
    )?;
    collection_update(
        &mut result,
        Update::Opened {
            handle: 2,
            at_ms: 12_043,
        },
    )?;
    collection_update(&mut result, Update::Configured { at_ms: 12_044 })?;
    for id in ReadId::ALL {
        let at_ms = 12_045_u64.checked_add(u64::try_from(id.index()).checked()?).checked()?;
        let [high, low] = id.did().to_be_bytes();
        let mut raw = vec![0x62, high, low];
        raw.extend(iter::repeat_n(1, id.expected_data_len().unwrap_or(1)));
        collection_update(&mut result, Update::Attempt { id, at_ms })?;
        collection_update(&mut result, Update::Submitted { id, at_ms })?;
        collection_update(
            &mut result,
            Update::RowHeader {
                id,
                at_ms,
                status: ReadStatus::Positive,
                length: u8::try_from(raw.len()).checked()?,
                pending: 0,
            },
        )?;
        collection_update(
            &mut result,
            Update::Chunk {
                id,
                offset: 0,
                bytes: Payload::new(&raw),
            },
        )?;
    }
    let mut trace = Trace::new();
    trace.step = Step::Closed;
    trace.ready_ms = Some(0);
    trace.sent_ms = Some(0);
    trace.first_ms = Some(1);
    trace.opened_ms = Some(1);
    trace.packets = 1;
    trace.prepared = 32;
    trace.last_ms = Some(10);
    collection_update(&mut result, Update::Trace(trace))?;
    collection_update(
        &mut result,
        Update::End {
            at_ms: 12_090,
            completed: true,
            fault: None,
            cleanup: CleanupOutcome::Clean,
            last_submission: Some(Submission {
                command: Command::Close,
                state: SendState::LocallyComplete,
                attempted_at_ms: Some(12_080),
                completed_at_ms: Some(12_080),
            }),
        },
    )?;
    identity_end(&mut result)?;
    check!(result.state().inspection.collection.as_ref().checked()?.successful());
    result.state_mut().page = 0;
    save(dir, "ngm-collector-result-synthetic", &result)?;
    Ok(())
}

/// Save synthetic scan, inspection, collection, slot and recovery scenes.
///
/// The first CLI argument names the directory. Trailing arguments are ignored.
/// All observations are synthetic and no device is contacted.
///
/// # Errors
/// Returns a missing directory, filesystem error or scene failure after any earlier writes.
fn main() -> Result<(), String> {
    let destination = env::args_os().nth(1).ok_or("missing output directory")?;
    let directory = Path::new(&destination);
    create_dir_all(directory).checked()?;
    let mut probe = Probe::new();
    probe.state_mut().radio_bus_hz = Some(2_500_000);
    // Deliberately synthetic measurements, not a device performance claim.
    probe.state_mut().diagnostics = ProbeDiagnostics {
        fps: Some(FrameRate {
            current: 19.8,
            average: 19.7,
        }),
        work: [Some(125), Some(68)],
        ram: Some(MemoryUse {
            used: 373_000,
            total: 0x0008_0000,
        }),
        stacks: [
            Some(MemoryUse {
                used: 7_000,
                total: 151_288,
            }),
            Some(MemoryUse {
                used: 4_000,
                total: 0x8000,
            }),
        ],
    };
    probe.state_mut().phase = RadioPhase::Scanning;
    probe.state_mut().encoder_connected = true;
    scan_gallery(directory, &mut probe)?;

    inspect_gallery(directory, &mut probe)?;

    detail_gallery(directory, &mut probe)?;

    saved_gallery(directory, &mut probe)?;

    slot_gallery(directory, &probe)?;
    save_timeout_scenes(directory, probe.state().diagnostics)?;
    save_identity_scenes(directory, probe.state().diagnostics)?;
    save_collection_scenes(directory, probe.state().diagnostics)?;
    failure_gallery(directory, &mut probe)?;

    Ok(())
}
/// Show the synthetic peer catalogue in `probe` and save scan states in `directory`.
///
/// # Errors
/// Returns fixture, rendering or file errors. Earlier images may already exist.
fn scan_gallery(
    directory: &Path,
    probe: &mut Probe,
) -> Result<(), String> {
    for (index, name) in [
        "SYNTHETIC peer A",
        "SYNTHETIC peer B",
        "SYNTHETIC peer C",
        "SYNTHETIC peer D",
        "SYNTHETIC peer E",
    ]
    .iter()
    .enumerate()
    {
        let mut data = vec![2, 1, 6, 3, 3, 0x0A, 0x18];
        data.push(u8::try_from(name.len().checked_add(1).checked()?).checked()?);
        data.push(9);
        data.extend_from_slice(name.as_bytes());
        probe.state_mut().catalog.observe(Advertisement::new(
            Peer {
                address: [0xC0, 0, 0, 0, 0, u8::try_from(index).checked()?],
                random: true,
            },
            ReportKind::Connectable,
            (-40_i8)
                .checked_sub(i8::try_from(index).checked()?.checked_mul(9).checked()?)
                .checked()?,
            &data,
            10_000_u64
                .checked_sub(u64::try_from(index).checked()?.checked_mul(1000).checked()?)
                .checked()?,
        ));
    }
    probe.state_mut().selected = 1;
    let selected_peer = probe.selected_device().checked()?.peer;
    probe.state_mut().catalog.observe(Advertisement::new(
        selected_peer,
        ReportKind::ScanResponse,
        -47,
        &[5, 0xFF, 0x34, 0x12, 0xDE, 0xAD, 5, 0x16, 0xF0, 0xFF, 1, 2],
        11_000,
    ));
    save(directory, "scan-synthetic", probe)?;
    probe.state_mut().fault_latch = FaultLatch::single(Fault::Scan);
    probe.state_mut().malformed_reports = 5;
    save(directory, "scan-latched-synthetic", probe)?;
    probe.state_mut().fault_latch = FaultLatch::single(Fault::Probe);
    save(directory, "error-latched-synthetic", probe)?;
    // The persistent fault code is the one-based position in Fault::ALL.
    let encoder_code = Fault::ALL
        .into_iter()
        .position(|fault| fault == Fault::Encoder)
        .checked()?
        .checked_add(1)
        .checked()?;
    probe.state_mut().fault_latch = FaultLatch::from_parts(
        Fault::Encoder.bit() | Fault::Scan.bit(),
        u8::try_from(encoder_code).checked()?,
    )
    .checked()?;
    check_eq!(probe.state().fault_latch.first(), Some(Fault::Encoder));
    probe.state_mut().screen = Screen::Details;
    probe.state_mut().phase = RadioPhase::Paused;
    probe.state_mut().page = page_count(probe).checked_sub(1).checked()?;
    save(directory, "fault-ledger-synthetic", probe)?;
    probe.state_mut().screen = Screen::List;
    probe.state_mut().phase = RadioPhase::Scanning;
    probe.state_mut().page = 0;
    probe.state_mut().fault_latch = FaultLatch::EMPTY;
    probe.state_mut().malformed_reports = 0;
    let pause = probe.input(Input::Back, 12_000).checked()?;
    probe.event(Event::State {
        revision: pause.revision,
        phase: RadioPhase::Paused,
        error: ProbeError::None,
    });
    probe.state_mut().encoder_connected = false;
    Ok(())
}
/// Inspect the selected peer of `probe`, saving entry screens in `directory`.
///
/// # Errors
/// Returns fixture, rendering or file errors. Earlier images may already exist.
fn inspect_gallery(
    directory: &Path,
    probe: &mut Probe,
) -> Result<(), String> {
    save(directory, "paused-synthetic", probe)?;
    check_eq!(
        probe.input(Input::Details, 12_000).map(|request| request.action),
        Some(Action::Scan(false))
    );
    probe.state_mut().phase = RadioPhase::Paused;
    save(directory, "advertisement-synthetic", probe)?;
    probe.state_mut().page = page_count(probe).checked_sub(1).checked()?;
    save(directory, "not-inspected-synthetic", probe)?;
    check!(matches!(
        probe.input(Input::Click, 12_000).map(|request| request.action),
        Some(Action::Inspect(_))
    ));
    probe.state_mut().phase = RadioPhase::Discovering;
    save(directory, "inspecting-synthetic", probe)?;
    probe.state_mut().phase = RadioPhase::Paused;
    Ok(())
}
/// Populate the inspection of `probe` and save each page in `directory`.
///
/// # Errors
/// Returns fixture, rendering or file errors. Earlier images may already exist.
fn detail_gallery(
    directory: &Path,
    probe: &mut Probe,
) -> Result<(), String> {
    populate_service(probe)?;
    probe.state_mut().inspection.complete = true;
    probe.state_mut().inspection.stages = [true; 4];
    probe.state_mut().inspection.cleanup_complete = true;
    probe.state_mut().inspection.ended_at_ms = Some(12_030);
    probe.state_mut().inspection.disconnect_reason = Some(0x16);
    probe.state_mut().inspection.link = Some(LinkInfo {
        connected_at_ms: 12_005,
        connect_elapsed_ms: 5,
        interval_us: 30_000,
        latency: 0,
        supervision_timeout_us: 4_000_000,
        att_mtu: Some(247),
    });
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
    // Include a binary, protected standard field and a second service's hash.
    probe
        .state_mut()
        .inspection
        .accept(InspectionItem::Characteristic(Characteristic {
            service_start: 1,
            declaration: 5,
            handle: 6,
            properties: 2,
            uuid: Uuid::from_wire(&[0x23, 0x2A]).checked()?,
        }));
    probe.state_mut().inspection.accept(InspectionItem::Value(InfoValue {
        service_start: 1,
        handle: 6,
        uuid: 0x2A23,
        value: Payload::empty(),
        result: ReadResult::Protected,
        failure: Some(FailureReason::Att(5)),
        elapsed_ms: 14,
    }));
    probe.state_mut().inspection.accept(InspectionItem::Service(Service {
        start: 12,
        end: 18,
        uuid: Uuid::from_wire(&[1, 0x18]).checked()?,
    }));
    probe
        .state_mut()
        .inspection
        .accept(InspectionItem::Characteristic(Characteristic {
            service_start: 12,
            declaration: 13,
            handle: 14,
            properties: 2,
            uuid: Uuid::from_wire(&[0x2A, 0x2B]).checked()?,
        }));
    probe.state_mut().inspection.accept(InspectionItem::Value(InfoValue {
        service_start: 12,
        handle: 14,
        uuid: 0x2B2A,
        value: Payload::new(&[0x10, 0x32, 0x54, 0x76, 0x98, 0xBA, 0xDC, 0xFE, 1, 2, 3, 4, 5, 6, 7, 8]),
        result: ReadResult::Ok,
        failure: None,
        elapsed_ms: 2,
    }));
    for page in 0..page_count(probe) {
        probe.state_mut().page = page;
        save(directory, &format!("details-{page}-synthetic"), probe)?;
    }
    Ok(())
}
/// Encode clean and abnormal snapshots of `probe` for `directory`.
///
/// # Errors
/// Returns fixture, rendering or file errors. Earlier images may already exist.
fn saved_gallery(
    directory: &Path,
    probe: &mut Probe,
) -> Result<(), String> {
    let mut bytes = [0; 8192];
    let size = capture::encode(
        probe,
        capture::BuildIdentity {
            source_digest: [0xA5; 32],
            cpu_hz: 280_000_000,
            spi_hz: 70_000_000,
            profile: capture::BuildProfile::Expert280,
            source_identity_available: true,
        },
        12_040,
        &mut bytes,
    )
    .checked()?;
    let mut decoder = capture::Decoder::new();
    let view = decoder.decode(bytes.get(..size).checked()?).checked()?;
    for page in 0..saved_page_count(&view) {
        let mut frame = AlignedFrame::boxed();
        render_saved(
            &mut St7789Renderer::new(&mut frame.0),
            &view,
            0,
            page,
            probe.state().diagnostics,
        )
        .checked()?;
        save_frame(directory, &format!("saved-{page}-synthetic"), &frame)?;
    }
    // Historical firmware could mark inventory complete despite an abnormal
    // terminal reason. Preserve that evidence and show its separate warning.
    probe.state_mut().inspection.disconnect_reason = Some(0x22);
    let abnormal_size = capture::encode(
        probe,
        capture::BuildIdentity {
            source_digest: [0xA5; 32],
            cpu_hz: 280_000_000,
            spi_hz: 70_000_000,
            profile: capture::BuildProfile::Expert280,
            source_identity_available: true,
        },
        12_040,
        &mut bytes,
    )
    .checked()?;
    let abnormal_view = decoder.decode(bytes.get(..abnormal_size).checked()?).checked()?;
    let mut frame = AlignedFrame::boxed();
    render_saved(
        &mut St7789Renderer::new(&mut frame.0),
        &abnormal_view,
        0,
        6,
        probe.state().diagnostics,
    )
    .checked()?;
    save_frame(directory, "saved-abnormal-termination-synthetic", &frame)?;
    probe.event(Event::FailureContext {
        revision: probe.state().request.revision,
        context: ConnectionFailureContext {
            local_error: None,
            disconnect_reason: Some(0x22),
        },
    });
    probe.state_mut().fault_latch = FaultLatch::single(Fault::Probe);
    save(directory, "termination-failure-synthetic", probe)?;
    probe.state_mut().inspection.disconnect_reason = Some(0x16);
    probe.state_mut().inspection.complete = true;
    probe.state_mut().failure = None;
    probe.state_mut().failure_context = ConnectionFailureContext::default();
    probe.state_mut().error = ProbeError::None;
    probe.state_mut().fault_latch = FaultLatch::EMPTY;
    Ok(())
}
/// Exercise slot operations on evidence from `probe` in `directory`.
///
/// # Errors
/// Returns fixture, rendering or file errors. Earlier images may already exist.
fn slot_gallery(
    directory: &Path,
    probe: &Probe,
) -> Result<(), String> {
    use capture_ui::{
        Action as CaptureAction,
        CaptureUi,
        Completion,
        Context,
        Input as CaptureInput,
        SaveAvailability,
        Slot,
        UiError,
    };
    let mut ui = CaptureUi::new();
    let saved_identity = names::SavedIdentity {
        peer: Peer {
            address: [0xC0, 0x12, 0x34, 0x56, 0x78, 0x9A],
            random: true,
        },
        name: Payload::new(b"SYNTHETIC NEEWER-TL21C LONG NAME"),
    };
    let context = Context {
        save: SaveAvailability::Ready,
        revision: probe.state().request.revision,
    };
    let CaptureAction::Refresh { id } = ui.input(CaptureInput::XHold, 2000, context).checked()? else {
        return Err("unexpected capture action during slot listing".into());
    };
    save_slots(directory, "slots-loading-synthetic", &ui, probe.state().diagnostics)?;
    check!(ui.complete(
        id,
        Completion::listed(
            [
                Slot::Saved { generation: 1 },
                Slot::Empty,
                Slot::Corrupt,
                Slot::Unsupported,
            ],
            [Some(saved_identity), None, None, None],
        ),
    ));
    for (name, input, at) in [
        ("slots-synthetic", CaptureInput::Turn(0), 2010),
        ("overwrite-synthetic", CaptureInput::XShort, 2030),
        ("slots-back-synthetic", CaptureInput::Back, 2040),
        ("slots-damaged-synthetic", CaptureInput::Turn(2), 2050),
        ("erase-confirm-synthetic", CaptureInput::XShort, 2070),
    ] {
        check_eq!(ui.input(input, at, context), None);
        save_slots(directory, name, &ui, probe.state().diagnostics)?;
    }
    let CaptureAction::Reset { id: reset_id, slot: _ } = ui.input(CaptureInput::Click, 2080, context).checked()? else {
        return Err("unexpected capture action during reset".into());
    };
    save_slots(directory, "resetting-synthetic", &ui, probe.state().diagnostics)?;
    check!(ui.complete(reset_id, Completion::reset()));
    check_eq!(ui.input(CaptureInput::Turn(-1), 2090, context), None);
    let CaptureAction::Save {
        id: save_id,
        overwrite: false,
        slot: _,
        revision: _,
    } = ui.input(CaptureInput::XShort, 2100, context).checked()?
    else {
        return Err("unexpected capture action during new save".into());
    };
    save_slots(directory, "saving-synthetic", &ui, probe.state().diagnostics)?;
    check!(ui.complete(
        save_id,
        Completion::saved(
            1,
            names::SavedIdentity {
                peer: Peer {
                    address: [0xDE, 0xAD, 0xBE, 0xEF, 0x12, 0x34],
                    random: false,
                },
                name: Payload::new(&[]),
            },
        ),
    ));
    save_slots(directory, "saved-slot-synthetic", &ui, probe.state().diagnostics)?;
    let CaptureAction::Load { id: load_id, slot: _ } = ui.input(CaptureInput::Click, 2110, context).checked()? else {
        return Err("unexpected capture action during loading".into());
    };
    save_slots(directory, "capture-loading-synthetic", &ui, probe.state().diagnostics)?;
    check!(ui.complete(load_id, Completion::failed(UiError::Storage)));
    save_slots(directory, "storage-error-synthetic", &ui, probe.state().diagnostics)?;
    check_eq!(ui.input(CaptureInput::Back, 2120, context), None);
    blocked_gallery(directory, probe.state().diagnostics, &mut ui, context, saved_identity)?;
    Ok(())
}
/// Show synthetic failures for `probe` and save recovery pages in `directory`.
///
/// # Errors
/// Returns fixture, rendering or file errors. Earlier images may already exist.
fn failure_gallery(
    directory: &Path,
    probe: &mut Probe,
) -> Result<(), String> {
    // Deliberately fabricated failure, not a diagnosis of any physical peer.
    probe.event(Event::Failure {
        revision: probe.state().request.revision,
        failure: InspectionFailure {
            stage: FailureStage::Characteristics,
            reason: FailureReason::Att(0x0E),
            range: Some((1, 9)),
            last_accepted: Some((2, 3)),
            rejected: None,
            elapsed_ms: Some(321),
        },
    });
    save(directory, "failure-synthetic", probe)?;
    probe.state_mut().failure = Some(InspectionFailure {
        stage: FailureStage::Characteristics,
        reason: FailureReason::DeclarationOrder,
        range: Some((1, 6)),
        last_accepted: Some((4, 5)),
        rejected: Some(RejectedDeclaration::from_wire(6, &[2, 7, 0, 0x29, 0x2A])),
        elapsed_ms: Some(119),
    });
    probe.state_mut().fault_latch = FaultLatch::single(Fault::Probe);
    probe.state_mut().page = 0;
    save(directory, "rejected-declaration-synthetic", probe)?;
    probe.state_mut().page = 1;
    save(directory, "rejected-context-synthetic", probe)?;
    check!(matches!(
        probe.input(Input::Click, 12_000).map(|request| request.action),
        Some(Action::Inspect(_))
    ));
    probe.state_mut().phase = RadioPhase::Paused;
    probe.event(Event::Failure {
        revision: probe.state().request.revision,
        failure: InspectionFailure {
            stage: FailureStage::Mtu,
            reason: FailureReason::Disconnected,
            range: None,
            last_accepted: None,
            rejected: None,
            elapsed_ms: Some(215),
        },
    });
    probe.event(Event::FailureContext {
        revision: probe.state().request.revision,
        context: ConnectionFailureContext {
            local_error: Some(FailureReason::InvalidValue),
            disconnect_reason: Some(0x16),
        },
    });
    save(directory, "mtu-failure-synthetic", probe)?;
    recovery_gallery(directory, probe)?;
    Ok(())
}

/// Return the synthetic vendor value handle for zero-based `index`.
///
/// # Errors
/// Returns an error when the three-handle stride exceeds the ATT handle space.
fn vendor_handle(index: usize) -> Result<u16, String> {
    u16::try_from(index)
        .checked()?
        .checked_mul(3)
        .and_then(|offset| offset.checked_add(3))
        .checked()
}

/// Save fully populated identity fields and counters in `dir` using synthetic `diagnostics`.
///
/// # Errors
/// Returns malformed evidence or an image error after any prior writes.
fn save_maximal(
    dir: &Path,
    diagnostics: ProbeDiagnostics,
) -> Result<(), String> {
    let mut maximal = identity_probe(diagnostics)?;
    let mut long_reply = vec![0x1F, 0x91, 0, 241];
    for (position, (byte, len)) in [(b'V', 64), (b'M', 64), (b'H', 64), (b'S', 40), (b'F', 5)]
        .into_iter()
        .enumerate()
    {
        if position > 0 {
            long_reply.push(b'\n');
        }
        long_reply.extend(iter::repeat_n(byte, len));
    }
    check_eq!(long_reply.len(), 245);
    identity_reply(&mut maximal, &long_reply)?;
    identity_end(&mut maximal)?;
    check!(maximal.state().inspection.identity.as_ref().checked()?.successful());
    identity_pages(dir, "max-fields", &mut maximal, 12_200)?;

    // Saturated counters/times exercise display widths, never imply a possible-duration device run.
    let evidence = maximal.state_mut().inspection.identity.as_mut().checked()?;
    evidence.metadata_mut().observed_bytes = u64::MAX;
    evidence.metadata_mut().sdu_count = u32::MAX;
    evidence.metadata_mut().max_sdu_bytes = u16::MAX;
    evidence.metadata_mut().updated_at_ms = u64::MAX;
    evidence.metadata_mut().ended_at_ms = Some(u64::MAX);
    evidence.metadata_mut().fault = Some(IdentityFault {
        stage: Stage::AwaitingInfo,
        at_ms: u64::MAX,
        reason: Reason::Transport(TransportFault {
            domain: TransportDomain::Local,
            code: Some(u16::MAX),
            partial_send: true,
        }),
    });
    for vendor in evidence.metadata_mut().vendor_values.iter_mut().flatten() {
        vendor.elapsed_ms = u32::MAX;
    }
    maximal.state_mut().inspection.ended_at_ms = Some(u64::MAX);
    maximal.state_mut().inspection.complete = false;
    maximal.state_mut().error = ProbeError::Transport;
    maximal.state_mut().fault_latch = FaultLatch::single(Fault::Capacity);
    identity_pages(dir, "max-counters", &mut maximal, u64::MAX)?;
    Ok(())
}

/// Populate `probe` with the synthetic device information service and manufacturer name.
///
/// # Errors
/// Returns malformed identifiers or exhausted inventory capacity.
fn populate_service(probe: &mut Probe) -> Result<(), String> {
    probe
        .state_mut()
        .inspection
        .services
        .push(Service {
            start: 1,
            end: 9,
            uuid: Uuid::from_wire(&[0x0A, 0x18]).checked()?,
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
            uuid: Uuid::from_wire(&[0x29, 0x2A]).checked()?,
        })
        .checked()?;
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
            value: Payload::new(b"Synthetic example only"),
            result: ReadResult::Ok,
        })
        .checked()?;

    Ok(())
}

/// Show a blocked `saved_identity` after refreshing `ui` under `context`.
///
/// Save images to `directory` with synthetic `diagnostics`.
///
/// # Errors
/// Returns a rejected transition or file failure after any earlier writes.
fn blocked_gallery(
    directory: &Path,
    diagnostics: ProbeDiagnostics,
    ui: &mut capture_ui::CaptureUi,
    context: capture_ui::Context,
    saved_identity: names::SavedIdentity,
) -> Result<(), String> {
    use capture_ui::{Action as CaptureAction, Completion, Input as CaptureInput, Slot};
    let CaptureAction::Refresh { id: refresh_id } = ui.input(CaptureInput::XHold, 3000, context).checked()? else {
        return Err("unexpected capture action during refresh".into());
    };
    check!(ui.complete(
        refresh_id,
        Completion::listed(
            [
                Slot::SavedBlocked { generation: 1 },
                Slot::Empty,
                Slot::Empty,
                Slot::Empty,
            ],
            [Some(saved_identity), None, None, None],
        ),
    ));
    check_eq!(ui.input(CaptureInput::Turn(-1), 3001, context), None);
    for (name, input, at) in [
        ("blocked-save-synthetic", CaptureInput::Turn(0), 3010),
        ("blocked-erase-confirm-synthetic", CaptureInput::XShort, 3020),
    ] {
        check_eq!(ui.input(input, at, context), None);
        save_slots(directory, name, ui, diagnostics)?;
    }

    Ok(())
}

/// Save post-disconnect diagnostics for `probe` in `directory`.
///
/// # Errors
/// Returns an unexpected navigation result or a file error after earlier writes.
fn recovery_gallery(
    directory: &Path,
    probe: &mut Probe,
) -> Result<(), String> {
    let back = probe.input(Input::Back, 12_000).checked()?;
    probe.event(Event::State {
        revision: back.revision,
        phase: RadioPhase::Fault,
        error: ProbeError::Cleanup,
    });
    probe.state_mut().dropped_reports = 31;
    *probe.state_mut().catalog.overflow_reports_mut() = 8;
    save(directory, "fault-synthetic", probe)?;
    probe.state_mut().catalog = Catalog::new();
    save(directory, "empty-fault-synthetic", probe)?;
    let pause = probe.input(Input::Back, 12_000).checked()?;
    probe.event(Event::State {
        revision: pause.revision,
        phase: RadioPhase::Paused,
        error: ProbeError::None,
    });
    save(directory, "empty-paused-synthetic", probe)?;
    probe.state_mut().scan_diagnostics.record(ScanFailure {
        kind: ScanErrorKind::InvalidSize,
        revision: 7,
        index: 1,
        total_reports: 3,
        report_bytes: 51,
        remaining_bytes: 10,
        declared_data_len: Some(31),
        at_ms: 11_000,
    });
    probe.state_mut().malformed_reports = probe.state().scan_diagnostics.total;
    check_eq!(
        probe.input(Input::Details, 12_000).map(|request| request.action),
        Some(Action::Scan(false))
    );
    probe.state_mut().phase = RadioPhase::Paused;
    save(directory, "scan-errors-synthetic", probe)?;
    probe.state_mut().page = page_count(probe).checked_sub(1).checked()?;
    save(directory, "scan-errors-lengths-synthetic", probe)?;
    probe.state_mut().boot = Some(BootEvidence {
        raw_reason: 1,
        boot_type: Some(0),
        previous: Some(ResetRecord {
            stage: ResetStage::Failure(RecoveryCause::RadioStartup),
            elapsed_ms: 15_000,
        }),
    });
    let pages = page_count(probe);
    for (index, page) in (0..pages).enumerate() {
        probe.state_mut().page = page;
        save(directory, &format!("reset-evidence-{index}-synthetic"), probe)?;
    }

    Ok(())
}
