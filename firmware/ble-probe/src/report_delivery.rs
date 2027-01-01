//! Lossy advertisements with an atomic saturation counter and status latch.
use core::cell::Cell;
use core::sync::atomic::AtomicU32;

use bt_hci::param::LeAdvReports;
use dashboard_core::discovery::ScanDiagnostics;
use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::channel::Channel;
use embassy_time::Instant;
use trouble_host::prelude::EventHandler;

use crate::reports::{Reports, ScanReport, parse_reports};
use crate::status::{Fault, Status, update_word};

/// Lossy bounded advertisement events; full queue increments a saturating drop counter.
pub(crate) static REPORTS: Channel<CriticalSectionRawMutex, ScanReport, 32> = Channel::new();

/// Saturating advertisement queue-overflow total.
pub(crate) static DROPPED_REPORTS: AtomicU32 = AtomicU32::new(0);
/// Atomic fault-priority latch and live/saved status adapter.
pub(crate) static STATUS: Status = Status::new();

/// Attempts to queue owned advertisement `event` immediately. Full capacity
/// latches a capacity fault and saturating drop count; no blocking or retry.
pub(crate) fn emit_report(event: ScanReport) {
    if REPORTS.try_send(event).is_err() {
        STATUS.record(Fault::Capacity);
        update_word(&DROPPED_REPORTS, |count| Some(count.saturating_add(1)));
    }
}

/// Coherent bounded malformed-report evidence from the radio owner.
pub(crate) static SCAN_DIAGNOSTICS: Mutex<CriticalSectionRawMutex, Cell<ScanDiagnostics>> =
    Mutex::new(Cell::new(ScanDiagnostics::new()));

impl EventHandler for Reports {
    /// Parses borrowed `reports` under the active revision, queues bounded owned
    /// events, and records malformed-batch counters/faults without blocking on UI.
    fn on_adv_report_data(
        &self,
        reports: LeAdvReports<'_>,
    ) {
        parse_reports(
            self.revision(),
            reports,
            Instant::now().as_millis(),
            emit_report,
            |failure| {
                STATUS.record(Fault::Scan);
                // Only this bounded Copy value crosses the critical section.
                SCAN_DIAGNOSTICS.lock(|cell| {
                    let mut diagnostics = cell.get();
                    diagnostics.record(failure);
                    cell.set(diagnostics);
                });
            },
        );
    }
}
