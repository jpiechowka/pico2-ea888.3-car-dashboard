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
//! Actual production aggregation and encoding, decoded by the Python contract.
use dashboard_host_validation::display::pipeline::{BufferId, FrameToken};
use dashboard_host_validation::display::telemetry::{FrameTrace, RenderTrace};
use dashboard_host_validation::display::window::{FrameWindow, WINDOW_US};
use dashboard_host_validation::input_trace::InputCounters;
use dashboard_host_validation::telemetry_protocol;
/// Emits two production frame-window reports and one synthetic OBD capability telemetry report to stdout.
/// Uses fixed microsecond/millisecond fixtures without device I/O; invariant/encoding/output failures panic.
fn main() {
    let mut window = FrameWindow::new(0);
    let frame = FrameTrace::finish(
        FrameToken {
            buffer: BufferId::First,
            sequence: 1,
        },
        RenderTrace::instant(10),
        20,
        30,
        153600,
    )
    .unwrap();
    window.record(frame).unwrap();
    for at in [WINDOW_US, 2 * WINDOW_US] {
        telemetry_protocol::frames(window.report(at, InputCounters::ZERO).unwrap().unwrap(), |line| {
            println!("{line}")
        })
        .unwrap();
    }
    let mut session = dashboard_host_validation::diagnostics::session::Session::new(0x7E8, 1).unwrap();
    let tx = session.poll(0).unwrap().unwrap();
    assert!(session.tx_completed(tx.token, 1).unwrap().is_none());
    let response =
        dashboard_host_validation::diagnostics::CanFrame::new(0x7E8, &[6, 0x41, 0, 0x08, 0x02, 0, 1, 0]).unwrap();
    assert!(session.receive(&response, 1, 3).unwrap().is_none());
    telemetry_protocol::diagnostics(1, 4, session.telemetry(), |line| println!("{line}")).unwrap();
}
