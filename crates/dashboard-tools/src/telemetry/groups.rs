//! Interleaved records keep separate frame and diagnostic sequence histories.
use alloc::collections::BTreeMap;
use alloc::collections::btree_map::Entry;

use serde::Serialize;

use super::histogram::{Histogram, distribution};
use super::{Counts, Rejection, Report, SCOPE};

mod diagnostic;
mod frame;

/// One complete lifetime snapshot has exactly these seven capability and sensor IDs.
const PIDS: [u64; 7] = [0, 5, 15, 32, 64, 66, 92];

/// Shared frame and diagnostic dispatch keys used by METRIC1 and END1.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    /// Software completion windows, kind zero.
    Frames,
    /// Diagnostic session snapshots, kind one.
    Diagnostics,
}

impl Kind {
    /// Decode the numeric stream `value` carried by a metric or end marker.
    /// Return the corresponding stream kind.
    ///
    /// Interleaved frame and diagnostic records must close only their own groups. See
    /// [`complete_interleaved_groups_and_empty_window`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/telemetry/tests.rs).
    ///
    /// # Errors
    /// Reject any number except zero or one.
    const fn decode(value: u64) -> Result<Self, &'static str> {
        match value {
            0 => Ok(Self::Frames),
            1 => Ok(Self::Diagnostics),
            _ => Err("unknown group kind"),
        }
    }

    /// Return the stable stream label used by incomplete-group errors.
    ///
    /// Two unfinished streams are reported in their opening order at EOF. See
    /// [`ambiguous_corruption_and_eof_order`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/telemetry/tests.rs).
    const fn label(self) -> &'static str {
        match self {
            Self::Frames => "frames",
            Self::Diagnostics => "diagnostics",
        }
    }
}

/// Decoded frame-window identity and totals before row correlation.
#[derive(Clone, Copy, Serialize)]
struct FrameHeader {
    /// Version one for numeric legacy cycles, two for availability-aware reports.
    record_version: u8,
    /// One-based report sequence within this boot.
    sequence: u64,
    /// Boot-relative start in microseconds.
    start_us: u64,
    /// Boot-relative end in microseconds.
    end_us: u64,
    /// Count of completed frames, at most `u32::MAX` after validation.
    frames: u64,
    /// Sum of RGB565 payload lengths in bytes.
    payload_bytes: u64,
    /// Render active cycles, absent for explicitly unavailable FRAME2 sums.
    active_cycles: Option<u64>,
    /// Producer-side rejected records.
    rejected: u64,
}

/// Decoded diagnostic identity and clocks before row correlation.
#[derive(Clone, Copy, Serialize)]
struct DiagnosticHeader {
    /// One-based report sequence within this boot.
    sequence: u64,
    /// Response CAN identifier.
    ecu: u64,
    /// Nonzero transport generation.
    epoch: u64,
    /// Boot-relative session time in milliseconds.
    session_ms: u64,
    /// Boot-relative export time in milliseconds.
    published_ms: u64,
}

/// Accepted frame report. Empty windows retain zero counts and absent distributions.
#[derive(Serialize)]
pub(super) struct Frame {
    /// Original version, sequence and producer totals.
    #[serde(flatten)]
    header: FrameHeader,
    /// Lifetime counters in INPUT1 order, without the sequence.
    inputs: [u64; 7],
    /// Exactly nine histograms in ascending metric order.
    metrics: Vec<Histogram>,
    /// Accepted software completions per second over the actual observation window.
    accepted_completion_rate_hz: f64,
}

/// Accepted diagnostic report. JSON map keys are decimal PID numbers.
#[derive(Serialize)]
pub(super) struct Diagnostic {
    /// Validated response identity, epoch and timestamps.
    #[serde(flatten)]
    header: DiagnosticHeader,
    /// Eight lifetime counters per PID in PID1 order.
    pids: BTreeMap<u64, [u64; 8]>,
    /// One compact millisecond histogram per PID.
    metrics: BTreeMap<u64, Histogram>,
}

/// Header retained until its matching end marker.
#[derive(Clone, Copy)]
enum Header {
    /// Software window.
    Frame(
        /// Frame identity, timing and totals.
        FrameHeader,
    ),
    /// Session snapshot.
    Diagnostic(
        /// Diagnostic identity and clocks.
        DiagnosticHeader,
    ),
}

impl Header {
    /// Return the stream and sequence of this header.
    ///
    /// Interleaved frame and diagnostic records must close only their own groups. See
    /// [`complete_interleaved_groups_and_empty_window`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/telemetry/tests.rs).
    const fn identity(self) -> (Kind, u64) {
        match self {
            Self::Frame(header) => (Kind::Frames, header.sequence),
            Self::Diagnostic(header) => (Kind::Diagnostics, header.sequence),
        }
    }
}

/// Unpublished rows for exactly one open stream.
struct Group {
    /// Header location for reporting unfinished groups in opening order.
    line: usize,
    /// Versioned identity for correlating rows.
    header: Header,
    /// Frame-only lifetime counters.
    inputs: Option<[u64; 7]>,
    /// Diagnostic lifetime counters indexed by PID.
    pids: BTreeMap<u64, [u64; 8]>,
    /// Frame or diagnostic metrics indexed by metric ID or PID.
    metrics: BTreeMap<u64, Histogram>,
    /// Any ambiguous error while open invalidates the entire group.
    bad: bool,
}

/// Parser state for a single capture. Only fully validated groups update history.
#[derive(Default)]
pub(super) struct Collector {
    /// At most one open group of each kind.
    active: BTreeMap<Kind, Group>,
    /// Greatest monotonic header sequence observed per stream.
    seen: Counts,
    /// True after the first accepted window with at least one completed frame.
    prior_frame: bool,
    /// Accepted frame history.
    frames: Vec<Frame>,
    /// Accepted diagnostic history.
    diagnostics: Vec<Diagnostic>,
    /// Errors in observation order, without raw row contents.
    errors: Vec<Rejection>,
}

/// Return the first recognized word-boundary tag and its unmodified payload from `line`.
/// Return `None` for unrelated traces. Prefix timestamps and severity labels are permitted.
///
/// Unrelated trace lines cannot create a telemetry record. See
/// [`unrecognized_input`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/telemetry/tests.rs).
fn record(line: &str) -> Option<(&str, &str)> {
    let mut remaining = line;
    while let Some((head, tail)) = remaining.split_once(',') {
        let tag = head
            .rsplit(|character: char| !character.is_alphanumeric() && character != '_')
            .next()?;
        if matches!(
            tag,
            "FRAME1" | "FRAME2" | "DIAG1" | "INPUT1" | "PID1" | "METRIC1" | "END1"
        ) {
            return Some((tag, tail));
        }
        remaining = tail;
    }
    None
}

/// Parse exactly `COUNT` unsigned decimal fields from `data`. Only `frame2` accepts the sixth token as
/// unavailable. Its numeric placeholder is never published as a real cycle count.
///
/// An explicitly unavailable cycle count retains its timing and record version. See
/// [`unavailable_cycles_preserve_timing_and_version`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/telemetry/tests.rs).
///
/// Return the numeric row in wire order.
///
/// # Errors
/// Reject invalid lengths, non-ASCII digits, signs and values exceeding u64.
fn numbers<const COUNT: usize>(
    data: &str,
    frame2: bool,
) -> Result<[u64; COUNT], &'static str> {
    let mut fields = data.split(',');
    let mut values = [0; COUNT];
    let mut overflow = false;
    for (index, slot) in values.iter_mut().enumerate() {
        let token = fields.next().ok_or("invalid integer record")?;
        if !(frame2 && index == 5 && token == "na") {
            if !(1..=20).contains(&token.len()) || !token.bytes().all(|byte| byte.is_ascii_digit()) {
                return Err("invalid integer record");
            }
            if let Ok(value) = token.parse() {
                *slot = value;
            } else {
                // Check the whole row's grammar before classifying a decimal overflow.
                overflow = true;
            }
        }
    }
    if fields.next().is_some() {
        return Err("invalid integer record");
    }
    if overflow {
        return Err("integer exceeds u64");
    }
    Ok(values)
}

impl Collector {
    /// Consume one decoded `text` line at one-based `number`, recording errors without the raw input.
    ///
    /// Unrelated trace lines cannot create a telemetry record. See
    /// [`unrecognized_input`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/telemetry/tests.rs).
    pub(super) fn line(
        &mut self,
        number: usize,
        text: &str,
    ) {
        if let Some((tag, data)) = record(text)
            && let Err(reason) = self.row(number, tag, data)
        {
            for group in self.active.values_mut() {
                group.bad = true;
            }
            self.errors.push(Rejection {
                line: Some(number),
                reason: reason.into(),
            });
        }
    }

    /// Route `tag` and `data` at line `number` to an independent group.
    ///
    /// Interleaved frame and diagnostic records must close only their own groups. See
    /// [`complete_interleaved_groups_and_empty_window`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/telemetry/tests.rs).
    ///
    /// # Errors
    /// Return the first invalid field, sequence or group violation. The caller poisons all remaining open groups.
    fn row(
        &mut self,
        number: usize,
        tag: &str,
        data: &str,
    ) -> Result<(), &'static str> {
        if data.chars().count() > 4096 {
            return Err("record too long");
        }
        match tag {
            "FRAME1" | "FRAME2" => {
                let version_two = tag == "FRAME2";
                let [sequence, start_us, end_us, frames, payload_bytes, cycles, rejected] = numbers(data, version_two)?;
                let active_cycles = (data.split(',').nth(5) != Some("na")).then_some(cycles);
                self.begin(
                    number,
                    Header::Frame(FrameHeader {
                        record_version: if version_two { 2 } else { 1 },
                        sequence,
                        start_us,
                        end_us,
                        frames,
                        payload_bytes,
                        active_cycles,
                        rejected,
                    }),
                )?;
            }
            "DIAG1" => {
                let [sequence, ecu, epoch, session_ms, published_ms] = numbers(data, false)?;
                self.begin(
                    number,
                    Header::Diagnostic(DiagnosticHeader {
                        sequence,
                        ecu,
                        epoch,
                        session_ms,
                        published_ms,
                    }),
                )?;
            }
            "END1" => {
                let [kind, sequence] = numbers(data, false)?;
                self.end(Kind::decode(kind)?, sequence)?;
            }
            "INPUT1" => {
                let [sequence, counters @ ..] = numbers::<8>(data, false)?;
                if self.current(Kind::Frames, sequence)?.inputs.replace(counters).is_some() {
                    return Err("duplicate input counters");
                }
            }
            "PID1" => {
                let [sequence, pid, counters @ ..] = numbers::<10>(data, false)?;
                let group = self.current(Kind::Diagnostics, sequence)?;
                if group.pids.insert(pid, counters).is_some() {
                    return Err("duplicate metric or PID");
                }
            }
            "METRIC1" => {
                let [stream, sequence, key, fields @ ..] = numbers::<14>(data, false)?;
                let kind = Kind::decode(stream)?;
                let group = self.current(kind, sequence)?;
                let Entry::Vacant(slot) = group.metrics.entry(key) else {
                    return Err("duplicate metric or PID");
                };
                let _stored = slot.insert(distribution(fields, kind == Kind::Diagnostics)?);
            }
            _ => return Err("unknown record"),
        }
        Ok(())
    }

    /// Start `header` on line `number`, reporting and discarding an unfinished predecessor of the same kind.
    /// Return success after recording the new group.
    ///
    /// Interleaved frame and diagnostic records must close only their own groups. See
    /// [`complete_interleaved_groups_and_empty_window`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/telemetry/tests.rs).
    ///
    /// # Errors
    /// Reject replayed or reset sequences after accounting for the displaced group.
    fn begin(
        &mut self,
        number: usize,
        header: Header,
    ) -> Result<(), &'static str> {
        let (kind, sequence) = header.identity();
        if let Some(prior) = self.active.remove(&kind) {
            self.errors.push(Rejection {
                line: Some(number),
                reason: format!("incomplete {} group {}", kind.label(), prior.header.identity().1),
            });
        }
        let last = match kind {
            Kind::Frames => &mut self.seen.frames,
            Kind::Diagnostics => &mut self.seen.diagnostics,
        };
        if sequence <= *last {
            return Err("replayed/reset header; split capture after reboot");
        }
        *last = sequence;
        if self
            .active
            .insert(
                kind,
                Group {
                    line: number,
                    header,
                    inputs: None,
                    pids: BTreeMap::new(),
                    metrics: BTreeMap::new(),
                    bad: false,
                },
            )
            .is_some()
        {
            return Err("overlapping telemetry headers");
        }
        Ok(())
    }

    /// Return the open group matching `kind` and `sequence` for mutable row admission.
    ///
    /// Interleaved frame and diagnostic records must close only their own groups. See
    /// [`complete_interleaved_groups_and_empty_window`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/telemetry/tests.rs).
    ///
    /// # Errors
    /// Return a foreign-sequence error without creating a group for the orphan.
    fn current(
        &mut self,
        kind: Kind,
        sequence: u64,
    ) -> Result<&mut Group, &'static str> {
        self.active
            .get_mut(&kind)
            .filter(|group| group.header.identity().1 == sequence)
            .ok_or("orphan or foreign sequence")
    }

    /// Close `kind` at its matching `sequence` and retain only a coherent, validated result.
    /// Return success for accepted groups.
    ///
    /// Interleaved frame and diagnostic records must close only their own groups. See
    /// [`complete_interleaved_groups_and_empty_window`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/telemetry/tests.rs).
    ///
    /// # Errors
    /// A foreign end leaves the group open. A matching end consumes even a rejected group.
    fn end(
        &mut self,
        kind: Kind,
        sequence: u64,
    ) -> Result<(), &'static str> {
        let Entry::Occupied(entry) = self.active.entry(kind) else {
            return Err("orphan or foreign sequence");
        };
        if entry.get().header.identity().1 != sequence {
            return Err("orphan or foreign sequence");
        }
        let group = entry.remove();
        if group.bad {
            return Err("group contains corrupt or duplicate rows");
        }
        match group.header {
            Header::Frame(header) => {
                let accepted = frame::validate(group, header, &self.frames, self.prior_frame)?;
                self.prior_frame |= header.frames != 0;
                self.frames.push(accepted);
            }
            Header::Diagnostic(header) => {
                let accepted = diagnostic::validate(group, header, self.diagnostics.last())?;
                self.diagnostics.push(accepted);
            }
        }
        Ok(())
    }

    /// Return accepted observations plus all line and EOF errors, counting missing sequences per stream.
    ///
    /// Two unfinished streams are reported in their opening order at EOF. See
    /// [`ambiguous_corruption_and_eof_order`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/telemetry/tests.rs).
    ///
    /// # Errors
    /// Reject an unrepresentable result count or inconsistent internal sequence accounting.
    pub(super) fn finish(mut self) -> Result<Report, String> {
        let mut open: Vec<_> = self.active.into_values().collect();
        open.sort_unstable_by_key(|group| group.line);
        for group in open {
            let (kind, sequence) = group.header.identity();
            self.errors.push(Rejection {
                line: None,
                reason: format!("incomplete {} group {sequence} at EOF", kind.label()),
            });
        }
        if self.frames.is_empty() && self.diagnostics.is_empty() {
            self.errors.push(Rejection {
                line: None,
                reason: "no complete recognized telemetry groups".into(),
            });
        }
        let missing = |observed: u64, accepted: usize| {
            let count = u64::try_from(accepted).map_err(|_overflow| "accepted group count overflow")?;
            observed.checked_sub(count).ok_or("inconsistent telemetry group count")
        };
        let missing_or_incomplete = Counts {
            frames: missing(self.seen.frames, self.frames.len())?,
            diagnostics: missing(self.seen.diagnostics, self.diagnostics.len())?,
        };
        Ok(Report {
            frames: self.frames,
            diagnostics: self.diagnostics,
            errors: self.errors,
            missing_or_incomplete,
            scope: SCOPE,
        })
    }
}
