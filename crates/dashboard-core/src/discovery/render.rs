//! Fixed landscape photographic UI. Pagination walks bounded records without allocating a document.
use core::fmt::{Arguments, Error as FormatError, Write as _};
use core::ops::Range;
use core::time::Duration;

use embedded_graphics::mono_font::ascii::{FONT_6X10, FONT_7X13, FONT_9X15};
use embedded_graphics::mono_font::{MonoFont, MonoTextStyle};
use embedded_graphics::pixelcolor::Rgb565;
use embedded_graphics::prelude::*;
use embedded_graphics::primitives::{PrimitiveStyle, Rectangle};
use embedded_graphics::text::Baseline;
use embedded_graphics::text::renderer::TextRenderer as _;
use heapless::String;

use super::{
    Action,
    AdFields,
    ErrorLatch,
    FailureReason,
    Fault,
    FaultLatch,
    InspectionFailure,
    LinkInfo,
    MemoryUse,
    PacketObservation,
    Payload,
    Probe,
    ProbeDiagnostics,
    ProbeError,
    RadioPhase,
    ReadResult,
    RejectedDeclaration,
    ScanDiagnostics,
    ScanErrorKind,
    Screen,
    Uuid,
    capture,
    capture_ui,
    info_label,
    names,
    printable,
};
use crate::ble::canyonero::reads::ReadId;
use crate::ble::termination;
use crate::diagnostic_values;
use crate::discovery::collection::counts::Counts;
use crate::health::restarts::BootEvidence;

/// Count a row first so even expressions inside `format_args!` (e.g. addresses)
/// run only for a visible row. Keep the actual formatter out of the expansion.
macro_rules! emit_row {
    ($emit:ident, $($args:tt)+) => {
        if $emit.advance() {
            $emit.formatted(format_args!($($args)+));
        }
    };
}
/// Shared raw ECU collection rows; rendering never creates command authority.
mod collection_view;
/// Shared live/saved adapter identity evidence rows with bounded text and raw bytes.
mod identity_view;
/// Full-screen dark background, in native RGB565 component ranges.
const BG: Rgb565 = Rgb565::new(2, 3, 4);
/// Highlighted selection/footer background.
const PANEL: Rgb565 = Rgb565::new(4, 6, 7);
/// Primary evidence/header text colour.
const WHITE: Rgb565 = Rgb565::new(30, 61, 30);
/// Secondary context and unavailable-value text colour.
const MUTED: Rgb565 = Rgb565::new(20, 42, 22);
/// Error, active selection and page-heading accent.
const RED: Rgb565 = Rgb565::new(31, 8, 6);
/// Evidence rows per page; 11-pixel spacing leaves the footer unobscured.
const LINES: usize = 10;
/// Returns empty-catalog status and recovery hint matching radio `phase`.
const fn empty_copy(phase: RadioPhase) -> (&'static str, &'static str) {
    match phase {
        RadioPhase::Scanning => {
            (
                "Listening for connectable advertisements",
                "Some devices may not advertise.",
            )
        }
        RadioPhase::Paused => ("Scan paused / no recorded peers", "Press Y to resume scanning."),
        RadioPhase::Fault => {
            (
                "Radio stopped / no recorded peers",
                "Automatic restart in about 2 seconds.",
            )
        }
        RadioPhase::Starting => ("Starting Bluetooth radio...", "If stalled, hold Y 2s to recover."),
        RadioPhase::Stopping => ("Waiting for radio to stop...", "Y: back / resume discovery."),
        RadioPhase::Connecting => ("Connecting to selected peer...", "Y: back / cancel inspection."),
        RadioPhase::Discovering => ("Inspecting selected peer...", "Y: back / cancel inspection."),
        RadioPhase::Disconnecting => ("Closing inspection connection...", "Y: back to discovery."),
    }
}
/// Returns the code-preserving status/recovery label for current `error`.
const fn error_copy(error: ProbeError) -> &'static str {
    match error {
        ProbeError::None => "Error:None",
        ProbeError::Scan => "Scan: failed; Y to rescan",
        ProbeError::Connect => "Connect: retry / Y back",
        ProbeError::Timeout => "Timeout: deadline; Y back",
        ProbeError::Discovery => "Discovery: failed; Y back",
        ProbeError::Capacity => "Capacity: partial results",
        ProbeError::Disconnected => "Disconnected: see details",
        ProbeError::Cleanup => "Cleanup: restarting",
        ProbeError::Transport => "Transport: failed; Y back",
        ProbeError::InvalidPeer => "InvalidPeer: Y to rescan",
    }
}
/// Returns current `probe` error text first, otherwise its latched fault header.
fn status_copy(probe: &Probe) -> &'static str {
    if probe.state().error != ProbeError::None {
        return error_copy(probe.state().error);
    }
    probe.state().fault_latch.header()
}
/// Returns whether `probe`'s active request explicitly inspects its selected
/// address/type identity; retained records alone do not establish a request.
fn gatt_requested(probe: &Probe) -> bool {
    probe
        .state()
        .request
        .action
        .peer()
        .is_some_and(|peer| probe.selected_device().is_some_and(|device| device.peer == peer))
}

/// Returns two footer rows for `probe` at boot-relative milliseconds `now_ms`.
///
/// Busy/fault/stale-advertisement states suppress unavailable Inspect actions;
/// retained GATT evidence is independent of advertisement freshness.
fn control_hints(
    probe: &Probe,
    now_ms: u64,
) -> [&'static str; 2] {
    if probe.state().screen == Screen::CollectionConfirm {
        if probe.collection_confirmation().is_none() {
            return [
                "Confirmation expired / no request sent",
                "Y: Back   Hold B 2s: New confirmation",
            ];
        }
        return [
            "Click/Hold A 2s: Confirm ECU reads",
            "Y: Cancel / no collection request",
        ];
    }
    let details = probe.state().screen == Screen::Details;
    // These phases ignore both Inspect inputs; keep the footer honest while
    // the radio acknowledges stop/disconnect, including after cancellation.
    let busy = matches!(
        probe.state().phase,
        RadioPhase::Stopping | RadioPhase::Connecting | RadioPhase::Discovering | RadioPhase::Disconnecting
    );
    let first = if probe.state().phase == RadioPhase::Fault {
        if details {
            "Turn/A/B: pages  GATT unavailable"
        } else {
            "Turn/A/B: select  GATT unavailable"
        }
    } else if busy {
        if details {
            "Turn/A/B: pages  GATT busy; please wait"
        } else {
            "Turn/A/B: select  GATT busy; please wait"
        }
    } else if let Some(peer) = probe.selected_device() {
        if peer.age_ms(now_ms) > 30_000 {
            if details {
                "Turn/A/B: pages  Advert old; Y to rescan"
            } else {
                "Turn/A/B: select  Advert old; rescan"
            }
        } else if probe.state().identity_mode {
            if details {
                "Turn/A/B: pages Click/X/Hold A 2s: INFO"
            } else {
                "Turn/A/B: select Click/Hold A 2s: INFO"
            }
        } else if details {
            if gatt_requested(probe) {
                "Turn/A/B: pages Click/X/Hold A 2s: Repeat"
            } else {
                "Turn/A/B: pages Click/X/Hold A 2s: Inspect"
            }
        } else {
            "Turn/A/B: select Click/Hold A 2s: Inspect"
        }
    } else if details {
        "Turn/A/B: pages  No peer to inspect"
    } else {
        "Turn/A/B: select  No peer selected"
    };
    [first, secondary_hint(probe, now_ms, details, busy)]
}

/// Returns the recovery and navigation row for `probe` at boot-relative `now_ms`.
///
/// `details` indicates the detail screen and `busy` a pending radio operation.
/// [`footer_only_offers_inspection_when_the_input_path_accepts_it_and_fits_its_rows`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/render.rs)
/// checks Y remains available while selection changes.
fn secondary_hint(
    probe: &Probe,
    now_ms: u64,
    details: bool,
    busy: bool,
) -> &'static str {
    if details {
        if busy && gatt_requested(probe) {
            "Y: Cancel / back to scan"
        } else if gatt_requested(probe) && probe.selected_device().is_some_and(|peer| peer.age_ms(now_ms) > 30_000) {
            "GATT retained here; Y: scan  Hold X: slots"
        } else {
            "Y: Back to scan"
        }
    } else if probe.selected_device().is_none() {
        if probe.state().fault_latch != FaultLatch::EMPTY {
            if matches!(probe.state().request.action, Action::Scan(true)) {
                "X: Fault details  Y: Pause scan"
            } else {
                "X: Fault details  Y: Resume scan"
            }
        } else if probe.state().scan_diagnostics.last.is_some() {
            if matches!(probe.state().request.action, Action::Scan(true)) {
                "X: Scan diagnostics  Y: Pause scan"
            } else {
                "X: Scan diagnostics  Y: Resume scan"
            }
        } else if matches!(probe.state().request.action, Action::Scan(true)) {
            "Y: Pause scan"
        } else {
            "Y: Resume scan"
        }
    } else if matches!(probe.state().request.action, Action::Scan(true)) {
        "X: Advert only (fresh)  Y: Pause scan"
    } else {
        "X: Advert only (fresh)  Y: Resume scan"
    }
}
/// Returns the 50-byte prefix of `args` used by the row tests.
#[cfg(test)]
fn line(args: Arguments<'_>) -> String<50> {
    let mut buffer = String::new();
    match format_lane(&mut buffer, args) {
        Ok(_) | Err(_) => buffer,
    }
}

/// Clears `scratch` and returns the formatted `args` borrowed until the next use.
///
/// # Errors
///
/// On capacity or formatter failure return the complete UTF-8 prefix already written.
/// [`reused_line_lane_preserves_prefixes_and_replaces_prefilled_text`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/render.rs)
/// checks the deliberate formatter failure after writing "partial".
fn format_lane<'lane>(
    scratch: &'lane mut String<50>,
    args: Arguments<'_>,
) -> Result<&'lane str, &'lane str> {
    scratch.clear();
    match scratch.as_mut_view().write_fmt(args) {
        Ok(()) => Ok(scratch.as_str()),
        Err(FormatError) => Err(scratch.as_str()),
    }
}

/// Formats `args` into `scratch` and returns the retained prefix even on a formatting failure.
///
/// [`reused_line_lane_preserves_prefixes_and_replaces_prefilled_text`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/render.rs)
/// checks the last complete UTF-8 write survives row overflow.
// One out-of-line writer for evidence and header rows. Inlining into the
// evidence callback duplicated the formatting loop and its ARM stack charge.
#[inline(never)]
fn line_into<'lane>(
    scratch: &'lane mut String<50>,
    args: Arguments<'_>,
) -> &'lane str {
    match format_lane(scratch, args) {
        Ok(retained) | Err(retained) => retained,
    }
}
/// Draws single-line sanitized ASCII `label` into `display` at top-left pixel (`left`, `top`)
/// in `color` using 6x10 glyphs.
///
/// Returns the first target error after possible
/// partial writes, or `Ok(())`; clipping is the caller's responsibility.
///
/// # Errors
///
/// Return the first target error. Pixels already drawn remain visible.
fn text<D>(
    display: &mut D,
    left: i32,
    top: i32,
    label: &str,
    color: Rgb565,
) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Rgb565>,
{
    font_text(display, Point::new(left, top), label, color, &FONT_6X10)
}
/// Draws sanitized single-line ASCII `label` into `display` at top-left `position`, in
/// `color` with `font`. Returns `Ok(())` or the first draw error; prior pixels remain.
#[inline(never)]
/// # Errors
///
/// Return the first target error. Pixels already drawn remain visible.
fn font_text<D>(
    display: &mut D,
    position: Point,
    label: &str,
    color: Rgb565,
    font: &MonoFont<'_>,
) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Rgb565>,
{
    // Every row is single-line ASCII (peer bytes are sanitized before here).
    // Use the same glyph renderer without Text's unused multiline/alignment pass.
    MonoTextStyle::new(font, color)
        .draw_string(label, position, Baseline::Top, display)
        .map(|_| ())
}

/// Returns one-decimal completed-frame Hz for `value`, `--` for absent,
/// negative or nonfinite values, and the shared overflow marker above range.
fn rate(value: Option<f32>) -> String<8> { diagnostic_values::rate_text(value) }

/// An observed numeric label or a static unavailable marker if conversion fails.
struct Reading<const N: usize>(
    /// A formatted measurement or the exact unit-specific unavailable marker.
    Result<String<N>, &'static str>,
);
impl<const N: usize> Reading<N> {
    /// Returns the rendered text, including the absent marker for missing RSSI in
    /// [`compact_rssi_label_preserves_signed_range_and_absence`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/render.rs).
    fn as_str(&self) -> &str { self.0.as_deref().unwrap_or_else(|marker| *marker) }
}

/// Returns signed `value` in dBm (at most seven bytes), or `RSSI?` when unavailable.
fn rssi(value: Option<i8>) -> Reading<8> {
    let mut out = String::new();
    if let Some(dbm) = value
        && write!(out.as_mut_view(), "{dbm}dBm").is_ok()
    {
        Reading(Ok(out))
    } else {
        Reading(Err("RSSI?"))
    }
}

/// Returns one-decimal percent for instrumented work `value` in tenths-percent
/// `0..=1000`, otherwise `--%`. This does not measure whole-core utilization.
fn work(value: Option<u16>) -> Reading<8> {
    let label = diagnostic_values::work_text(value.map(u32::from));
    if label == "--" {
        Reading(Err("--%"))
    } else {
        Reading(Ok(label))
    }
}

/// Returns used/total KiB for byte counts in `value` with shared upward rounding,
/// or `--/--K` when absent or outside admitted memory bounds.
fn memory(value: Option<MemoryUse>) -> Reading<12> {
    let mut label = String::new();
    if let Some((used, total)) = value.and_then(|sample| diagnostic_values::memory_kib(sample.used, sample.total))
        && write!(label.as_mut_view(), "{used}/{total}K").is_ok()
    {
        Reading(Ok(label))
    } else {
        Reading(Err("--/--K"))
    }
}

/// Paints current-Pico `values` in independent clipped header lanes on `display`.
///
/// Returns `Ok(())` or the first target error after possible partial writes;
/// stack values remain observed samples, not continuous high-water marks.
/// Each lane lies within the fixed screen bounds, so callers pass the original
/// target without adding a redundant full-screen clip around these lane clips.
/// Reuses caller-owned `scratch` for each lane; text borrows end before the next format.
///
/// # Errors
///
/// Return the first target error. Pixels already drawn remain visible.
fn telemetry<D>(
    display: &mut D,
    values: ProbeDiagnostics,
    scratch: &mut String<50>,
) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Rgb565>,
{
    let mut fps = display.clipped(&Rectangle::new(Point::new(10, 25), Size::new(152, 10)));
    text(
        &mut fps,
        10,
        25,
        line_into(
            scratch,
            format_args!(
                "FPS {} AVG {}",
                rate(values.fps.map(|sample| sample.current)).as_str(),
                rate(values.fps.map(|sample| sample.average)).as_str()
            ),
        ),
        WHITE,
    )?;
    let mut cpu = display.clipped(&Rectangle::new(Point::new(166, 25), Size::new(144, 10)));
    text(
        &mut cpu,
        166,
        25,
        line_into(
            scratch,
            format_args!(
                "W C0 {} C1 {}",
                work(values.work[0]).as_str(),
                work(values.work[1]).as_str()
            ),
        ),
        WHITE,
    )?;
    let mut ram = display.clipped(&Rectangle::new(Point::new(10, 37), Size::new(300, 10)));
    text(
        &mut ram,
        10,
        37,
        line_into(
            scratch,
            format_args!(
                "Static {} SP0 {} SP1 {}",
                memory(values.ram).as_str(),
                memory(values.stacks[0]).as_str(),
                memory(values.stacks[1]).as_str()
            ),
        ),
        MUTED,
    )
}
/// Fills pixel rectangle (`left`, `top`, `width`, `height`) in `color` on `display`. Returns `Ok(())`
/// or the target error with any earlier writes retained; does not add clipping.
///
/// # Errors
///
/// Return the first target error. Pixels already drawn remain visible.
fn rect<D>(
    display: &mut D,
    left: i32,
    top: i32,
    width: u32,
    height: u32,
    color: Rgb565,
) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Rgb565>,
{
    Rectangle::new(Point::new(left, top), Size::new(width, height))
        .into_styled(PrimitiveStyle::with_fill(color))
        .draw(display)
}
/// Returns a recognized standard label for `uuid`, including Bluetooth-base
/// aliases, or empty text for an unrecognized UUID; conveys no compatibility.
fn uuid_label(uuid: Uuid) -> &'static str {
    match uuid.short() {
        Some(0x1800) => "Generic Access",
        Some(0x1801) => "Generic Attribute",
        Some(0x180A) => "Device Information",
        Some(0x180F) => "Battery",
        Some(0x2A00) => "Device Name",
        Some(0x2A01) => "Appearance",
        Some(0x2A19) => "Battery Level",
        Some(sample) => info_label(sample).unwrap_or(""),
        None => "",
    }
}
// Count and draw share a concrete writer and one formatting buffer across the
// traversal. Keep the callback inside the writer, not as a formatter parameter:
// otherwise LLVM specializes the whole packet/record tree for each callback.
/// Counts or streams bounded evidence without allocating a complete document.
struct EvidenceLines<'lane> {
    /// Optional borrowed row consumer; absent mode avoids value formatting.
    output: Option<&'lane mut dyn FnMut(&str)>,
    /// Rows visited; bounded protocol inventories keep arithmetic below usize limits.
    count: usize,
    /// Half-open ordinal range accepted by the consumer after advancing the count.
    visible: Range<usize>,
    /// Reused 50-byte ASCII row buffer, borrowed only during each callback.
    scratch: String<50>,
}
impl<'lane> EvidenceLines<'lane> {
    /// Returns an empty traversal with `output` as its optional row sink;
    /// `None` counts rows without invoking formatters.
    fn new(output: Option<&'lane mut dyn FnMut(&str)>) -> Self {
        Self {
            output,
            count: 0,
            visible: 0..usize::MAX,
            scratch: String::new(),
        }
    }

    /// Returns a traversal for zero-based `page`. Calls `output` only for that
    /// page's rows, even when the requested start or end saturates.
    fn page(
        page: usize,
        output: &'lane mut dyn FnMut(&str),
    ) -> Self {
        let start = page.saturating_mul(LINES);
        Self {
            visible: start..start.saturating_add(LINES),
            ..Self::new(Some(output))
        }
    }

    /// Counts one row unconditionally. Returns whether its value is needed.
    fn advance(&mut self) -> bool {
        let ordinal = self.count;
        self.count = self.count.saturating_add(1);
        self.output.is_some() && self.visible.contains(&ordinal)
    }

    /// Counts one row and sends `value` unchanged to the sink when present.
    /// The caller provides bounded ASCII; this path does not truncate.
    fn text(
        &mut self,
        value: &str,
    ) {
        if self.advance()
            && let Some(output) = self.output.as_mut()
        {
            output(value);
        }
    }

    /// Counts one row and, with an active sink, sanitizes the first 50 `bytes` into
    /// existing scratch: ASCII 32..=126 survives and every other byte becomes `?`.
    /// Empty input emits an empty row. The callback borrows scratch only for this call;
    /// no source bytes are changed or retained and later rows replace the scratch text.
    #[inline(never)]
    fn printable(
        &mut self,
        bytes: &[u8],
    ) {
        if self.advance()
            && let Some(output) = self.output.as_mut()
        {
            self.scratch.clear();
            for &byte in bytes.iter().take(self.scratch.capacity()) {
                if self
                    .scratch
                    .push(if (32..=126).contains(&byte) {
                        char::from(byte)
                    } else {
                        '?'
                    })
                    .is_err()
                {
                    break;
                }
            }
            output(&self.scratch);
        }
    }

    /// Formats `args` after the caller has counted a visible row, retaining any
    /// successfully written UTF-8 prefix on formatting/capacity failure.
    /// The borrowed view retains the scratch capacity and shares writer code.
    #[inline(never)]
    fn formatted(
        &mut self,
        args: Arguments<'_>,
    ) {
        if let Some(output) = self.output.as_mut() {
            output(line_into(&mut self.scratch, args));
        }
    }

    /// Counts one row and, with a sink, writes set GATT `properties` bit labels
    /// in wire-bit order into existing scratch. Zero emits `None`; all eight
    /// labels fit its 50 bytes. The callback borrows the row only for this call.
    fn properties(
        &mut self,
        properties: u8,
    ) {
        if self.advance()
            && let Some(output) = self.output.as_mut()
        {
            self.scratch.clear();
            for (bit, label) in [
                (1, "Bcast"),
                (2, "R"),
                (4, "WriteCmd"),
                (8, "W"),
                (16, "Notify"),
                (32, "Indicate"),
                (64, "Signed"),
                (128, "Ext"),
            ] {
                if properties & bit != 0
                    && ((!self.scratch.is_empty() && self.scratch.push(' ').is_err())
                        || self.scratch.push_str(label).is_err())
                {
                    output("! Property row exceeds capacity");
                    return;
                }
            }
            output(if self.scratch.is_empty() {
                "None"
            } else {
                self.scratch.as_str()
            });
        }
    }

    /// Emits/counts `uuid` as reversed wire bytes without separators; malformed
    /// lengths are capped to its 16-byte storage, including zero-length rows.
    fn uuid(
        &mut self,
        uuid: Uuid,
    ) {
        self.hex_line(uuid.bytes.get(..usize::from(uuid.len)).unwrap_or(&uuid.bytes), true);
    }

    // Raw rows contain at most 16 bytes. UUID rows reverse those bytes and omit
    // spaces. Fixed nibbles avoid per-byte fmt state and a second line buffer.
    /// Counts/emits `bytes` in uppercase hex; `uuid_order` reverses bytes and
    /// omits spaces. Callers use at most 16 bytes so the 50-byte row cannot fill.
    #[inline(never)]
    fn hex_line(
        &mut self,
        bytes: &[u8],
        uuid_order: bool,
    ) {
        if self.advance()
            && let Some(output) = self.output.as_mut()
        {
            self.scratch.clear();

            let mut remaining = bytes.iter();
            while let Some(&byte) = if uuid_order {
                remaining.next_back()
            } else {
                remaining.next()
            } {
                if !uuid_order && !self.scratch.is_empty() && self.scratch.push(' ').is_err() {
                    output("! Hex row exceeds capacity");
                    return;
                }
                if super::advertisement::push_hex(&mut self.scratch, byte).is_err() {
                    output("! Hex row exceeds capacity");
                    return;
                }
            }
            output(&self.scratch);
        }
    }
}
/// Sends all `bytes` to `emit` in wire-order rows of at most 16 bytes; empty
/// input emits no rows, and partial final rows retain every byte.
fn hex(
    bytes: &[u8],
    emit: &mut EvidenceLines<'_>,
) {
    for chunk in bytes.chunks(16) {
        emit.hex_line(chunk, false);
    }
}
/// Sends `title`, raw `payload` prefix and parsed AD fields to `emit`, retaining
/// its truncation indicator; parsing never triggers radio operations.
fn packet(
    title: &str,
    payload: &Payload<31>,
    emit: &mut EvidenceLines<'_>,
) {
    packet_bytes(title, payload.as_slice(), payload.truncated, emit);
}
/// Sends `title`, raw `bytes`, `truncated` status and decoded AD fields to
/// `emit`.
///
/// Bad AD lengths stop decoding after an explicit marker; raw bytes
/// remain visible. Names are sanitized and incomplete UUID chunks are marked.
#[inline]
fn packet_bytes(
    title: &str,
    bytes: &[u8],
    truncated: bool,
    emit: &mut EvidenceLines<'_>,
) {
    emit_row!(
        emit,
        "{title}: {} bytes{}",
        bytes.len(),
        if truncated { " [TRUNCATED]" } else { "" }
    );
    if bytes.is_empty() {
        emit.text("No payload received");
        return;
    }
    emit.text("RAW HEX (wire order)");
    hex(bytes, emit);
    for field in AdFields::new(bytes) {
        let Ok(item) = field else {
            emit.text("! MALFORMED advertisement length");
            break;
        };
        match (item.kind, item.data) {
            (1, &[flags]) => emit_row!(emit, "Flags: 0x{flags:02X}"),
            (8 | 9, _) => {
                emit.text(if item.kind == 9 {
                    "Complete name:"
                } else {
                    "Shortened name:"
                });
                emit.printable(item.data);
            }
            (0x0A, &[level]) => emit_row!(emit, "TX power: {} dBm", i8::from_be_bytes([level])),
            (0xFF, &[low, high, ..]) => {
                emit_row!(emit, "Manufacturer ID: 0x{:04X}", u16::from_le_bytes([low, high]));
            }
            (2..=7, _) => {
                let width = match item.kind {
                    2 | 3 => 2,
                    4 | 5 => 4,
                    _ => 16,
                };
                emit.text(if item.kind & 1 == 1 {
                    "Service UUIDs (complete list):"
                } else {
                    "Service UUIDs (incomplete list):"
                });
                for chunk in item.data.chunks(width) {
                    if let Some(uuid) = Uuid::from_wire(chunk).filter(|_| chunk.len() == width) {
                        emit.uuid(uuid);
                        let label = uuid_label(uuid);
                        if !label.is_empty() {
                            emit.text(label);
                        }
                    } else {
                        emit.text("! MALFORMED UUID field");
                    }
                }
            }
            _ => {
                emit_row!(emit, "AD type 0x{:02X}: {} bytes (see raw)", item.kind, item.data.len());
            }
        }
    }
}
/// Sends `title` and optional `observation` timestamp/RSSI to `emit`; `now` is
/// the same boot's snapshot milliseconds.
///
/// A future observation reports age
/// unavailable, and absent evidence never becomes a zero measurement.
#[inline]
fn packet_observation(
    title: &str,
    observation: Option<PacketObservation>,
    now: u64,
    emit: &mut EvidenceLines<'_>,
) {
    emit_row!(emit, "{title} observation:");
    if let Some(value) = observation {
        emit_row!(emit, "Type: {:?} / at {} ms", value.kind, value.at_ms);
        match now.checked_sub(value.at_ms) {
            Some(age) => emit_row!(emit, "Age at snapshot: {age} ms"),
            None => emit.text("Age unavailable: clock before observation"),
        }
        match value.rssi {
            Some(reading) => emit_row!(emit, "Packet RSSI: {reading} dBm"),
            None => emit.text("Packet RSSI: unavailable"),
        }
    } else {
        emit.text("Not observed");
    }
}
/// Sends optional observed `link`, four inventory `stages`, acknowledged
/// `cleanup` and optional HCI `disconnect` reason to `emit`.
///
/// Stage completion
/// is not compatibility; acknowledged cleanup can still have abnormal termination.
#[inline]
fn link_details(
    link: Option<LinkInfo>,
    stages: [bool; 4],
    cleanup: bool,
    disconnect: Option<u8>,
    emit: &mut EvidenceLines<'_>,
) {
    emit.text("LINK / OBSERVED PARAMETERS");
    if let Some(observed) = link {
        emit_row!(emit, "Connected at: {} ms", observed.connected_at_ms);
        emit_row!(emit, "Connect elapsed: {} ms", observed.connect_elapsed_ms);
        emit_row!(
            emit,
            "Interval: {} us / latency {}",
            observed.interval_us,
            observed.latency
        );
        emit_row!(emit, "Supervision timeout: {} us", observed.supervision_timeout_us);
        match observed.att_mtu {
            Some(mtu) => emit_row!(emit, "ATT MTU: {mtu} bytes"),
            None => emit.text("ATT MTU: unavailable"),
        }
    } else {
        emit.text("No connection parameters observed");
    }
    emit.text("INVENTORY STAGES / ended is not compatibility");
    for (name, complete) in ["Services", "Characteristics", "Descriptors", "Standard reads"]
        .into_iter()
        .zip(stages)
    {
        emit_row!(emit, "{name}: {}", if complete { "ended" } else { "partial / not run" });
    }
    emit.text(if cleanup {
        "Disconnect cleanup: acknowledged"
    } else {
        "Disconnect cleanup: not acknowledged"
    });
    match disconnect {
        Some(code) => {
            emit_row!(emit, "Disconnect reason: 0x{code:02X}");
            emit.text(termination::reason_label(code));
        }
        None => emit.text("Disconnect reason: unavailable"),
    }
    if cleanup && link.is_some() && !termination::normal_reason(disconnect) {
        emit.text("Termination not clean / inspect reason");
    }
}
/// Sends admitted `record` to `emit`, including handles, UUIDs and exact raw
/// successful read bytes.
///
/// Invalid standard lengths and truncated values stay
/// explicit; readable text is sanitized and no CCCD/write is performed.
#[inline]
fn record_details(
    record: capture::Record<'_>,
    emit: &mut EvidenceLines<'_>,
) {
    use capture::Record;
    match record {
        Record::Collection(row) => collection_view::row(row, emit),
        Record::CollectionEnvelope(raw) => collection_view::terminal(raw, emit),
        Record::Service(service) => {
            emit_row!(emit, "SERVICE {:04X}-{:04X}", service.start, service.end);
            emit.uuid(service.uuid);
            let label = uuid_label(service.uuid);
            if !label.is_empty() {
                emit.text(label);
            }
        }
        Record::Characteristic(characteristic) => {
            emit_row!(
                emit,
                "CHAR {:04X} / service {:04X}",
                characteristic.handle,
                characteristic.service_start
            );
            emit.uuid(characteristic.uuid);
            let label = uuid_label(characteristic.uuid);
            if !label.is_empty() {
                emit.text(label);
            }
            emit_row!(
                emit,
                "Decl {:04X} / properties 0x{:02X}",
                characteristic.declaration,
                characteristic.properties
            );
            emit.properties(characteristic.properties);
        }
        Record::Descriptor(descriptor) => {
            emit_row!(
                emit,
                "DESCRIPTOR {:04X} / characteristic {:04X}",
                descriptor.handle,
                descriptor.characteristic_handle
            );
            emit_row!(emit, "Service {:04X} / UUID:", descriptor.service_start);
            emit.uuid(descriptor.uuid);
            if descriptor.uuid.short() == Some(0x2902) {
                emit.text("Client configuration / not written");
            }
        }
        Record::Value(reading) => {
            emit_row!(
                emit,
                "STANDARD READ / {} ({:04X})",
                info_label(reading.uuid).unwrap_or("Value"),
                reading.uuid
            );
            emit_row!(
                emit,
                "Read service {:04X} / handle {:04X}",
                reading.service_start,
                reading.handle
            );
            emit_row!(emit, "Outcome: {:?} / {} ms", reading.result, reading.elapsed_ms);
            if let Some(error) = reading.failure {
                reason_line("Read error", error, emit);
            }
            if reading.result == ReadResult::Ok {
                if !reading.length_valid() {
                    emit.text("! Unexpected standard length; raw retained");
                }
                for chunk in reading.bytes.chunks(48) {
                    emit.printable(chunk);
                }
                emit.text("Value RAW HEX:");
                hex(reading.bytes, emit);
            }
            if reading.truncated {
                emit.text("! VALUE TRUNCATED");
            }
        }
    }
}
/// Sends `title` and stable `reason` label plus any numeric code to `emit`.
#[inline]
fn reason_line(
    title: &str,
    reason: FailureReason,
    emit: &mut EvidenceLines<'_>,
) {
    if let Some(code) = reason.code() {
        emit_row!(emit, "{title}: {} 0x{code:02X}", reason.label());
    } else {
        emit_row!(emit, "{title}: {}", reason.label());
    }
}
/// Emits shared fields of borrowed `failure` in wire-evidence order through `emit`.
/// Callers retain their distinct live/saved headings and connection-context policy.
#[inline]
fn failure_details(
    failure: &InspectionFailure,
    emit: &mut EvidenceLines<'_>,
) {
    reason_line("Reason", failure.reason, emit);
    if let Some(elapsed) = failure.elapsed_ms {
        emit_row!(emit, "Stage elapsed: {elapsed} ms");
    }
    if let Some((start, end)) = failure.range {
        emit_row!(emit, "Query range {start:04X}-{end:04X}");
    }
    if let Some((decl, value)) = failure.last_accepted {
        emit_row!(emit, "Last accepted decl {decl:04X} / value {value:04X}");
    }
    rejected_details(failure.rejected.as_ref(), emit);
}
/// Emits global `scan` counts and optional last-error fields through `emit`.
///
/// `now` is live boot-relative milliseconds (age may be unavailable); None retains
/// the saved observation timestamp. Only live rows include the batch-stop explanation.
fn scan_details(
    scan: &ScanDiagnostics,
    now: Option<u64>,
    emit: &mut EvidenceLines<'_>,
) {
    emit_row!(emit, "Bad batches {} / size {}", scan.total, scan.invalid_size);
    emit_row!(emit, "Invalid value {}", scan.invalid_value);
    if let Some(last) = scan.last.as_ref() {
        match now {
            Some(snapshot) => {
                if let Some(age_ms) = snapshot.checked_sub(last.at_ms) {
                    emit_row!(
                        emit,
                        "Last {:?} / {}s ago",
                        last.kind,
                        Duration::from_millis(age_ms).as_secs()
                    );
                } else {
                    emit_row!(emit, "Last {:?} / age unavailable", last.kind);
                }
            }
            None => emit_row!(emit, "Last {:?} / at {} ms", last.kind, last.at_ms),
        }
        let invalid_count = !(1..=25).contains(&last.total_reports)
            && last.index == 0
            && last.kind == ScanErrorKind::InvalidValue
            && last.declared_data_len.is_none();
        let trailing = (1..=25).contains(&last.total_reports)
            && last.index == last.total_reports
            && last.kind == ScanErrorKind::InvalidSize
            && last.declared_data_len.is_none()
            && last.remaining_bytes != 0;
        if invalid_count || trailing {
            emit_row!(emit, "Scan revision {}", last.revision);
            if invalid_count {
                emit_row!(emit, "Invalid batch report count: {}", last.total_reports);
            } else {
                emit_row!(emit, "Trailing bytes after {} declared reports", last.total_reports);
            }
        } else {
            emit_row!(
                emit,
                "Scan revision {} / entry {}/{}",
                last.revision,
                u16::from(last.index) + 1,
                last.total_reports
            );
        }
        if now.is_some() {
            emit.text(if invalid_count || trailing {
                "Parsing stops at the first batch failure"
            } else {
                "Parsing stops at the first bad entry in a batch"
            });
        }
        emit_row!(
            emit,
            "Report bytes {} / remaining {}",
            last.report_bytes,
            last.remaining_bytes
        );
        match last.declared_data_len {
            Some(length) => emit_row!(emit, "Declared data length: {length}"),
            None if invalid_count || trailing => emit.text("Data length: not a record failure"),
            None => emit.text("Declared data length: missing header byte"),
        }
        emit.text("One record needs 10 + data length bytes");
    }
}
/// Sends selected-peer evidence from `probe` to `emit`, computing advertisement
/// ages at boot-relative milliseconds `now`.
///
/// GATT rows require an explicit
/// matching inspect request; they remain retained when advertisements age.
fn peer_details(
    probe: &Probe,
    now: u64,
    emit: &mut EvidenceLines<'_>,
) {
    let Some(device) = probe.selected_device() else {
        emit.text("No selected device");
        return;
    };
    emit.text("PEER / ADVERTISEMENT EVIDENCE");
    name_details(names::device_name(device), emit);
    emit_row!(
        emit,
        "{} / {}",
        device.peer.to_string().as_str(),
        device.peer.kind_label()
    );
    emit_row!(
        emit,
        "Seen {}s ago / {} reports",
        Duration::from_millis(device.age_ms(now)).as_secs(),
        device.reports
    );
    match device.rssi {
        Some(rssi) => emit_row!(emit, "RSSI: {rssi} dBm (not distance)"),
        None => emit.text("RSSI unavailable"),
    }
    packet_observation("Advertisement", device.advertisement_meta, now, emit);
    packet("ADVERTISEMENT", &device.advertisement, emit);
    packet_observation("Scan response", device.response_meta, now, emit);
    packet("SCAN RESPONSE", &device.response, emit);
    if !gatt_requested(probe) {
        emit.text("GATT not inspected");
        emit.text("Advertisement only / no connection requested");
        emit.text("When ready: Click/X connects + inspects GATT");
        return;
    }
    let inspection = &probe.state().inspection;
    emit.text("GATT / EXPLICIT INSPECTION");
    emit.text("Advert age does not invalidate these records");
    emit.text(
        if inspection.complete && inspection.omitted == 0 && inspection.malformed == 0 {
            "Enumeration ended"
        } else {
            match probe.state().phase {
                RadioPhase::Stopping => "Waiting for scan / connection cleanup",
                RadioPhase::Connecting => "Connecting to selected peer",
                RadioPhase::Discovering => "GATT inspection in progress",
                RadioPhase::Disconnecting => "Disconnecting / partial results",
                RadioPhase::Starting | RadioPhase::Scanning | RadioPhase::Paused | RadioPhase::Fault => {
                    "Partial / not completed"
                }
            }
        },
    );
    emit_row!(
        emit,
        "Omitted {} / rejected records {}",
        inspection.omitted,
        inspection.malformed
    );
    emit_row!(
        emit,
        "{} primary services / {} characteristics",
        inspection.services.len(),
        inspection.characteristics.len()
    );
    emit_row!(
        emit,
        "{} descriptors / {} standard reads",
        inspection.descriptors.len(),
        inspection.values.len()
    );
    link_details(
        inspection.link,
        inspection.stages,
        inspection.cleanup_complete,
        inspection.disconnect_reason,
        emit,
    );
    for service in &inspection.services {
        record_details(capture::Record::Service(*service), emit);
    }
    for characteristic in &inspection.characteristics {
        record_details(capture::Record::Characteristic(*characteristic), emit);
    }
    for descriptor in &inspection.descriptors {
        record_details(capture::Record::Descriptor(*descriptor), emit);
    }
    for reading in &inspection.values {
        record_details(
            capture::Record::Value(capture::ValueRef {
                service_start: reading.service_start,
                handle: reading.handle,
                uuid: reading.uuid,
                result: reading.result,
                failure: reading.failure,
                elapsed_ms: reading.elapsed_ms,
                bytes: reading.value.as_slice(),
                truncated: reading.value.truncated,
            }),
            emit,
        );
    }
}
/// Traverses current `probe` evidence into `emit` using snapshot milliseconds
/// `now` for ages. Preserves peer failures separately from global scan/fault/boot
/// evidence and makes no radio or storage requests.
#[inline]
fn details(
    probe: &Probe,
    now: u64,
    emit: &mut EvidenceLines<'_>,
) {
    if gatt_requested(probe)
        && let Some(collection) = probe.state().inspection.collection.as_ref()
    {
        collection_view::summary(collection.summary(), || Counts::from(collection), emit);
        for id in ReadId::ALL {
            collection_view::row(collection.row(id), emit);
        }
        if let Some(kind) = collection.summary().terminal_kind {
            collection_view::terminal(
                capture::TerminalRef {
                    kind,
                    declared_len: collection.summary().terminal_len,
                    raw: collection.terminal(),
                },
                emit,
            );
        }
    }
    if probe.state().identity_mode && gatt_requested(probe) {
        identity_view::details(probe.state().inspection.identity.as_ref(), emit);
    }
    if let Some(failure) = probe.state().failure.as_ref().filter(|_| gatt_requested(probe)) {
        emit_row!(emit, "GATT FAILURE / {}", failure.stage.label());
        failure_details(failure, emit);
        if let Some(error) = probe.state().failure_context.local_error {
            if let Some(code) = error.code() {
                emit_row!(emit, "Host ingress: {} 0x{code:02X}", error.label());
            } else {
                emit_row!(emit, "Host ingress: {}", error.label());
            }
        }
        match probe.state().failure_context.disconnect_reason {
            Some(code) => emit_row!(emit, "HCI disconnect: 0x{code:02X}"),
            None => emit.text("HCI disconnect: unavailable"),
        }
        emit.text("Partial records retained; Y returns to scan");
    }
    peer_details(probe, now, emit);
    fault_details(Some(probe.state().fault_latch), emit);
    boot_details(probe.state().boot, emit);
    radio_clock_details(probe.state().radio_bus_hz, emit);
    if probe.state().scan_diagnostics.last.is_some() {
        emit.text("GLOBAL HCI SCAN ERRORS / since boot");
        emit.text("Not attributed to the selected device");
        scan_details(&probe.state().scan_diagnostics, Some(now), emit);
    }
}
/// Sends sanitized chunks of optional `source` and its exact provenance to
/// `emit`; cached/shortened/truncated labels remain untrusted device input.
#[inline]
fn name_details(
    source: Option<names::NameRef<'_>>,
    emit: &mut EvidenceLines<'_>,
) {
    let Some(name) = source else {
        emit.text("Name unavailable in observed evidence");
        emit.text("Explicit Inspect may read a GAP Device Name");
        return;
    };
    for chunk in name.bytes.chunks(50) {
        emit.printable(chunk);
    }
    emit_row!(
        emit,
        "Name source: {} / {}",
        name.source.label(),
        if name.cached { "cached" } else { "packet/read" }
    );
    emit.text(if name.complete && !name.truncated {
        "Name: complete (untrusted device label)"
    } else {
        "Name: shortened/truncated (untrusted label)"
    });
    if let Some(at) = name.observed_at_ms {
        emit_row!(emit, "Name observed at: {at} ms");
    }
}
/// Sends optional `source` reset metadata to `emit`, keeping retained stage/time
/// distinct from a proven cause and distinguishing absent evidence.
fn boot_details(
    source: Option<BootEvidence>,
    emit: &mut EvidenceLines<'_>,
) {
    emit.text("BOOT RESET / hardware and retained evidence");
    let Some(boot) = source else {
        emit.text("Boot evidence not recorded");
        return;
    };
    emit_row!(emit, "Reset: {} / raw 0x{:08X}", boot.label(), boot.raw_reason);
    if let Some(kind) = boot.boot_type {
        emit_row!(emit, "ROM boot type: 0x{kind:02X}");
    } else {
        emit.text("ROM boot type: unavailable");
    }
    if let Some(previous) = boot.previous {
        emit_row!(emit, "Previous stage: {}", previous.stage.label());
        emit_row!(emit, "Previous boot observation: {} ms", previous.elapsed_ms);
        emit.text("Last observation; not proven reset cause");
        emit.text("Previous image unknown; time may saturate");
    } else {
        emit.text("Previous watchdog stage: unavailable");
    }
    emit.text("Power removal may erase retained evidence");
}
/// Sends optional `source` membership and first-recorded source to `emit`;
/// `None` means legacy capture evidence was not recorded, not an empty latch.
fn fault_details(
    source: Option<FaultLatch>,
    emit: &mut EvidenceLines<'_>,
) {
    emit.text("LED FAULTS / global since recovery");
    let Some(latch) = source else {
        emit.text("Not recorded by this legacy capture");
        return;
    };
    emit_row!(emit, "Latched mask: 0x{:03X}", latch.bits());
    if let Some(first) = latch.first() {
        emit_row!(emit, "First recorded: {}", first.label());
        emit.text("Recording order; not a proven root cause");
        for fault in Fault::ALL {
            if latch.contains(fault) {
                emit_row!(emit, "Latched: {}", fault.label());
            }
        }
        emit.text("Live latch clears only with Hold Y 2s");
    } else {
        emit.text("No faults recorded since recovery");
    }
}
/// Sends configured bus `hz` to `emit`, or an unavailable marker for `None`;
/// this is retained configuration metadata, not a measured frequency.
#[inline]
fn radio_clock_details(
    hz: Option<u32>,
    emit: &mut EvidenceLines<'_>,
) {
    match hz {
        Some(clock) => emit_row!(emit, "Radio GSPI: {clock} Hz (configured)"),
        None => emit.text("Radio GSPI: not recorded"),
    }
}
/// Borrows optional `rejected` declaration for this call, sending its rows to
/// `emit` without retaining or copying the evidence.
///
/// Decoded value handles remain
/// unvalidated and its 19-byte prefix is distinguished from complete raw data.
#[inline]
fn rejected_details(
    rejected: Option<&RejectedDeclaration>,
    emit: &mut EvidenceLines<'_>,
) {
    if let Some(declaration) = rejected {
        emit_row!(
            emit,
            "Rejected decl {:04X} / {} bytes",
            declaration.handle(),
            declaration.length()
        );
        match declaration.value_handle() {
            Some(reading) => emit_row!(emit, "Rejected value field: {reading:04X} (unvalidated)"),
            None => emit.text("Rejected value field: missing"),
        }
        emit.text(if usize::from(declaration.length()) > declaration.bytes().len() {
            "Rejected RAW HEX prefix (first 19 bytes)"
        } else {
            "Rejected RAW HEX (wire order)"
        });
        hex(declaration.bytes(), emit);
    }
}
/// Returns at least one ten-row detail page for `probe`, independent of current
/// screen/page. Counts without formatting; age text changes do not change rows.
///
/// # Examples
///
/// Even an empty catalogue has a diagnostics page.
///
/// ```rust
/// use dashboard_core::discovery::{Probe, page_count};
/// let probe = Probe::new();
/// assert!(page_count(&probe) >= 1, "the diagnostics view is navigable");
/// ```
#[inline]
#[must_use = "Use the page count to bound live detail navigation."]
pub fn page_count(probe: &Probe) -> usize {
    let mut lines = EvidenceLines::new(None);
    details(probe, 0, &mut lines);
    lines.count.div_ceil(LINES).max(1)
}
/// Traverses validated saved `view` into `emit` with frozen boot-relative
/// timestamps, source identity and raw record bytes.
///
/// Current live state never
/// replaces capture evidence; no radio/storage operation is initiated.
#[inline]
fn saved_details(
    view: &capture::CaptureView<'_>,
    emit: &mut EvidenceLines<'_>,
) {
    let metadata = view.metadata();
    if let Some(summary) = metadata.collection.as_ref() {
        collection_view::summary(summary, || Counts::from(view), emit);
    }
    emit.text("SAVED EVIDENCE / frozen boot-relative timestamps");
    name_details(names::capture_name(view), emit);
    emit_row!(
        emit,
        "{} / {}",
        metadata.peer.to_string().as_str(),
        metadata.peer.kind_label()
    );
    emit_row!(emit, "Captured at: {} ms", metadata.captured_at_ms);
    emit_row!(emit, "Request revision: {}", metadata.revision);
    emit_row!(emit, "Radio {:?} / {:?}", metadata.phase, metadata.error);
    if metadata.identity_mode == Some(true) {
        identity_view::details(metadata.identity.as_ref(), emit);
    }
    fault_details(metadata.fault_latch, emit);
    boot_details(metadata.boot, emit);
    radio_clock_details(metadata.radio_bus_hz, emit);
    emit_row!(emit, "First seen: {} ms", metadata.first_seen_ms);
    emit_row!(emit, "Last seen: {} ms", metadata.last_seen_ms);
    emit_row!(emit, "Reports: {}", metadata.reports);
    match metadata.rssi {
        Some(reading) => emit_row!(emit, "Latest RSSI: {reading} dBm (not distance)"),
        None => emit.text("Latest RSSI: unavailable"),
    }
    packet_observation(
        "Advertisement",
        metadata.advertisement.observation(),
        metadata.captured_at_ms,
        emit,
    );
    packet_bytes(
        "ADVERTISEMENT",
        metadata.advertisement.bytes(),
        metadata.advertisement.truncated(),
        emit,
    );
    packet_observation(
        "Scan response",
        metadata.response.observation(),
        metadata.captured_at_ms,
        emit,
    );
    packet_bytes(
        "SCAN RESPONSE",
        metadata.response.bytes(),
        metadata.response.truncated(),
        emit,
    );
    saved_gatt(view, emit);
    emit.text("GLOBAL SCAN EVIDENCE / not peer-attributed");
    emit_row!(
        emit,
        "Reports dropped {} / malformed {}",
        metadata.dropped_reports,
        metadata.malformed_reports
    );
    emit_row!(emit, "Catalogue full reports {}", metadata.catalog_overflow_reports);
    scan_details(&metadata.scan_diagnostics, None, emit);
    emit.text("CAPTURE BUILD / configured clocks, not measured");
    emit_row!(emit, "Profile {:?}", metadata.build.profile);
    emit_row!(
        emit,
        "CPU {} Hz / SPI {} Hz",
        metadata.build.cpu_hz,
        metadata.build.spi_hz
    );
    emit.text(if metadata.build.source_identity_available {
        "Source digest (raw byte order):"
    } else {
        "Source identity unavailable; digest bytes:"
    });
    hex(&metadata.build.source_digest, emit);
    emit.text(if metadata.collection.is_some() {
        "Fixed ECU reads; raw evidence remains unqualified"
    } else if metadata.identity_mode == Some(true) {
        "INFO only; no pairing, ECU requests or polling"
    } else {
        "No pairing, arbitrary reads, writes or ECU data"
    });
    emit.text("Enumeration does not prove adapter compatibility");
    emit.text("USB serial export retains the exact capture bytes");
}
/// Append inspection data from `view` to `emit` only for an explicitly requested inspection.
///
/// A saved 0x2902 descriptor retains its own handle 4 and its parent handle 3 in
/// [`saved_lines_preserve_extreme_numbers_raw_values_and_capture_provenance`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/render.rs).
#[inline]
fn saved_gatt(
    view: &capture::CaptureView<'_>,
    emit: &mut EvidenceLines<'_>,
) {
    let metadata = view.metadata();
    if metadata.gatt_requested {
        emit.text("GATT / explicit inspection evidence");
        emit.text(
            if metadata.complete && metadata.omitted == 0 && metadata.malformed == 0 {
                "Enumeration ended"
            } else {
                "Partial / not completed"
            },
        );
        let [services, characteristics, descriptors, values] = view.counts();
        emit_row!(emit, "{services} services / {characteristics} characteristics");
        emit_row!(emit, "{descriptors} descriptors / {values} standard reads");
        emit_row!(emit, "Omitted {} / rejected {}", metadata.omitted, metadata.malformed);
        if let Some(at) = metadata.started_at_ms {
            emit_row!(emit, "Inspection start: {at} ms");
        }
        if let Some(at) = metadata.ended_at_ms {
            emit_row!(emit, "Inspection end: {at} ms");
        }
        link_details(
            metadata.link,
            metadata.stages,
            metadata.cleanup_complete,
            metadata.disconnect_reason,
            emit,
        );
        if let Some(failure) = metadata.failure.as_ref() {
            emit_row!(emit, "FAILURE / {}", failure.stage.label());
            failure_details(failure, emit);
        }
        if let Some(reason) = metadata.failure_context.local_error {
            reason_line("Host ingress", reason, emit);
        }
        if let Some(code) = metadata.failure_context.disconnect_reason {
            emit_row!(emit, "HCI disconnect: 0x{code:02X}");
        }
        for record in view.records() {
            record_details(record, emit);
        }
    } else {
        emit.text("GATT not inspected / no connection requested");
    }
}
/// Returns at least one ten-row page for validated `view` without reconstructing
/// a Probe or formatting dynamic row values.
///
/// # Examples
///
/// A peer with one advertisement retains multiple pages of frozen evidence.
///
/// ```rust
/// use dashboard_core::discovery::saved_page_count;
/// # use dashboard_core::discovery::{Advertisement, Peer, Probe, ReportKind};
/// # use dashboard_core::discovery::capture::{BuildIdentity, BuildProfile, CaptureError, Decoder};
/// # let mut probe = Probe::new();
/// # probe.state_mut().catalog.observe(Advertisement::new(
/// #     Peer { address: [1; 6], random: false },
/// #     ReportKind::Connectable, -40, &[2, 1, 6], 0,
/// # ));
/// # let build = BuildIdentity {
/// #     source_digest: [0; 32],
/// #     source_identity_available: false,
/// #     cpu_hz: 150_000_000,
/// #     spi_hz: 37_500_000,
/// #     profile: BuildProfile::Stock,
/// # };
/// # let mut bytes = [0; 8192];
/// # let mut decoder = Decoder::new();
/// let saved = decoder.encode(&probe, build, 1, &mut bytes).and_then(|length| {
///     decoder.decode(bytes.get(..length).ok_or(CaptureError::Truncated)?)
/// });
/// let pages = saved.map(|view| saved_page_count(&view));
/// assert!(matches!(pages, Ok(total) if total > 1), "metadata and raw evidence span pages");
/// ```
#[inline]
#[must_use = "Use the page count to bound saved detail navigation."]
pub fn saved_page_count(view: &capture::CaptureView<'_>) -> usize {
    if let Some(pages) = view.known_pages() {
        return pages.get();
    }
    let mut lines = EvidenceLines::new(None);
    saved_details(view, &mut lines);
    lines.count.div_ceil(LINES).max(1)
}
/// Clears fixed 320x240 `display` and paints `title` with current-Pico `diagnostics`.
/// Reuses `scratch` for telemetry; returns `Ok(())` or the first target error, leaving prior writes intact.
///
/// # Errors
///
/// Return the first target error. Pixels already drawn remain visible.
fn capture_header<D>(
    display: &mut D,
    title: &str,
    diagnostics: ProbeDiagnostics,
    scratch: &mut String<50>,
) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Rgb565>,
{
    {
        let mut clipped = display.clipped(&Rectangle::new(Point::zero(), Size::new(320, 240)));
        rect(&mut clipped, 0, 0, 320, 240, BG)?;
        font_text(&mut clipped, Point::new(10, 5), title, WHITE, &FONT_9X15)?;
    }
    telemetry(display, diagnostics, scratch)
}
/// Stream `visit` into ten fixed text rows on `display` at zero-based `page`.
///
/// Returns unit after the traversal. No extra document or framebuffer is retained.
///
/// # Errors
///
/// Return the first draw error and stop writing pixels while the traversal finishes.
/// [`all_screens_clip_larger_targets_and_propagate_first_draw_error`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/tests/discovery_render.rs)
/// checks that a failed write on the saved screen prevents any more pixel writes.
#[inline]
fn page_rows<D, Visit>(
    display: &mut D,
    page: usize,
    visit: Visit,
) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Rgb565>,
    Visit: FnOnce(&mut EvidenceLines<'_>),
{
    let mut positions = (88_i32..198_i32).step_by(11);
    let mut result = Ok(());
    visit(&mut EvidenceLines::page(page, &mut |content| {
        if result.is_ok()
            && let Some(top) = positions.next()
        {
            result = text(display, 10, top, content, WHITE);
        }
    }));
    result
}
/// Borrows the validated capture; never reconstructs or copies a complete Probe.
///
/// Paints `view` into the 320x240 clip of `target`. Zero-based `slot` is labelled
/// 1..4 or unknown; `page` clamps to the final evidence page. `diagnostics` are
/// current-Pico header values, distinct from the frozen body. Returns `Ok(())`
/// or the first drawing error after partial writes; capture/selection stay unchanged.
///
/// # Errors
///
/// Return the first target error. Pixels already drawn remain visible.
///
/// # Examples
///
/// A disconnected target rejects even a clamped last page of a valid capture.
///
/// ```rust
/// use dashboard_core::discovery::{ProbeDiagnostics, render_saved};
/// # use embedded_graphics::pixelcolor::Rgb565;
/// # use embedded_graphics::prelude::{DrawTarget, OriginDimensions, Pixel, Size};
/// # /// Simulates a display link that fails on the first write.
/// # struct Offline;
/// # impl OriginDimensions for Offline {
/// #     /// Return the actual panel dimensions.
/// #     #[inline]
/// #     fn size(&self) -> Size { Size::new(320, 240) }
/// # }
/// # impl DrawTarget for Offline {
/// #     type Color = Rgb565;
/// #     type Error = &'static str;
/// #
/// #     /// Returns unit on empty input.
/// #     ///
/// #     /// # Errors
/// #     /// Reject the first nonempty batch of `pixels`.
/// #     #[inline]
/// #     fn draw_iter<I>(
/// #         &mut self,
/// #         pixels: I,
/// #     ) -> Result<(), Self::Error>
/// #     where
/// #         I: IntoIterator<Item = Pixel<Self::Color>>,
/// #     {
/// #         if pixels.into_iter().next().is_some() {
/// #             Err("offline")
/// #         } else {
/// #             Ok(())
/// #         }
/// #     }
/// # }
/// # use dashboard_core::discovery::capture::{BuildIdentity, BuildProfile, CaptureError, Decoder};
/// # use dashboard_core::discovery::{Advertisement, Peer, Probe, ReportKind};
/// # let mut probe = Probe::new();
/// # probe.state_mut().catalog.observe(Advertisement::new(
/// #     Peer {
/// #         address: [1; 6],
/// #         random: false,
/// #     },
/// #     ReportKind::Connectable,
/// #     -40,
/// #     &[2, 1, 6],
/// #     0,
/// # ));
/// # let build = BuildIdentity {
/// #     source_digest: [0; 32],
/// #     source_identity_available: false,
/// #     cpu_hz: 150_000_000,
/// #     spi_hz: 37_500_000,
/// #     profile: BuildProfile::Stock,
/// # };
/// # let mut bytes = [0; 8192];
/// # let mut decoder = Decoder::new();
/// let saved = decoder
///     .encode(&probe, build, 1, &mut bytes)
///     .and_then(|length| decoder.decode(bytes.get(..length).ok_or(CaptureError::Truncated)?));
/// let painting = saved.map(|view| {
///     render_saved(
///         &mut Offline,
///         &view,
///         0,
///         usize::MAX,
///         ProbeDiagnostics::default(),
///     )
/// });
/// assert_eq!(painting, Ok(Err("offline")), "preserve the target error");
/// ```
#[inline]
pub fn render_saved<D>(
    target: &mut D,
    view: &capture::CaptureView<'_>,
    slot: u8,
    page: usize,
    diagnostics: ProbeDiagnostics,
) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Rgb565>,
{
    let mut scratch = String::new();
    capture_header(target, "SAVED BLE CAPTURE", diagnostics, &mut scratch)?;
    // Use the same screen target as live rendering so text/shape code is shared.
    let mut clipped = target.clipped(&Rectangle::new(Point::zero(), Size::new(320, 240)));
    let display = &mut clipped;
    let pages = saved_page_count(view);
    let selected_page = page.min(pages.saturating_sub(1));
    let heading = if slot < 4 {
        line_into(
            &mut scratch,
            format_args!(
                "Slot {} / read only / {}/{}",
                slot.saturating_add(1),
                selected_page.saturating_add(1),
                pages
            ),
        )
    } else {
        line_into(
            &mut scratch,
            format_args!("Slot -- / read only / {}/{}", selected_page.saturating_add(1), pages),
        )
    };
    text(display, 10, 61, heading, RED)?;
    page_rows(display, selected_page, |emit| saved_details(view, emit))?;
    rect(display, 0, 204, 320, 36, PANEL)?;
    text(display, 8, 206, "Turn/A/B: pages  X/Y: back to slots", WHITE)?;
    text(display, 8, 217, "Header: current Pico / body: saved evidence", MUTED)?;
    text(display, 8, 228, "Hold Y 2s: recover scan; saves retained", MUTED)
}
/// Returns the directory-state label for `slot`, preserving unknown, damaged
/// and replacement-blocked states rather than treating them as empty.
const fn slot_label(slot: capture_ui::Slot) -> &'static str {
    use capture_ui::Slot;
    match slot {
        Slot::Unknown => "Not loaded",
        Slot::Empty => "Empty",
        Slot::Saved { generation: _ } => "Saved capture",
        Slot::SavedBlocked { generation: _ } => "Saved / replacement blocked",
        Slot::Corrupt => "Damaged capture",
        Slot::Unsupported => "Unsupported format",
        Slot::Unavailable => "Storage unavailable",
    }
}
/// Returns recovery guidance for `error`; `pending` means the storage owner still
/// holds a request. Released timeouts imply neither successful I/O nor zero effects.
const fn ui_error(
    error: capture_ui::UiError,
    pending: bool,
) -> &'static str {
    use capture_ui::UiError;
    match error {
        UiError::NoPeer => "Select a peer before saving",
        UiError::Busy => "Wait for the active operation to finish",
        UiError::Empty => "Slot is empty; X saves current evidence",
        UiError::Storage => "Storage failed; refresh slots before retry",
        UiError::Corrupt => "Damaged slot; X offers explicit erase",
        UiError::Unsupported => "Unknown format; export before erasing",
        UiError::Unavailable => "Storage unavailable; hold X to refresh",
        UiError::Timeout if pending => "Timed out; owner must finish before retry",
        UiError::Timeout => "Timed out; Y back to review slots",
        UiError::ConfirmationExpired => "Confirmation expired; no change made",
        UiError::Changed => "Evidence changed; review then confirm again",
        UiError::Clock => "Clock changed; retry the gesture",
        UiError::Exhausted => "Request limit reached; restart required",
    }
}
/// Draw the four directory entries and selection from `ui`.
///
/// Returns unit after all text and fills reach `display` through the supplied `scratch` lane.
///
/// # Errors
///
/// Return the first target error with earlier writes retained.
#[inline]
fn slot_rows<D>(
    display: &mut D,
    ui: &capture_ui::CaptureUi,
    scratch: &mut String<50>,
) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Rgb565>,
{
    for ((index, &slot), top) in ui.slots().iter().enumerate().zip((78_i32..).step_by(30)) {
        // The full-screen capture header already erased every unfocused row.
        if usize::from(ui.selected()) == index {
            rect(display, 6, top, 308, 29, PANEL)?;
            rect(display, 6, top, 3, 29, RED)?;
        }
        let stored = ui.identities().get(index).and_then(Option::as_ref);
        let title = if let Some(identity) = stored {
            let name = printable::<31>(identity.name.as_slice());
            line_into(
                scratch,
                format_args!(
                    "{} {} | {}",
                    index.saturating_add(1),
                    if matches!(slot, capture_ui::Slot::SavedBlocked { generation: _ }) {
                        "Protected"
                    } else {
                        "Saved"
                    },
                    if name.is_empty() { "Unnamed" } else { name.as_str() }
                ),
            )
        } else {
            line_into(
                scratch,
                format_args!("Slot {} / {}", index.saturating_add(1), slot_label(slot)),
            )
        };
        text(display, 14, top.saturating_add(1), title, WHITE)?;
        let detail =
            if let capture_ui::Slot::Saved { generation } | capture_ui::Slot::SavedBlocked { generation } = slot {
                if let Some(identity) = stored {
                    line_into(
                        scratch,
                        format_args!(
                            "{} {} / gen {generation}",
                            if identity.peer.random { "R" } else { "P" },
                            identity.peer.to_string().as_str()
                        ),
                    )
                } else {
                    line_into(scratch, format_args!("Generation {generation}"))
                }
            } else {
                line_into(
                    scratch,
                    format_args!(
                        "{}",
                        if matches!(slot, capture_ui::Slot::Corrupt | capture_ui::Slot::Unsupported) {
                            "Export first; never erased automatically"
                        } else {
                            "USB serial provides read-only recovery"
                        }
                    ),
                )
            };
        text(display, 14, top.saturating_add(14), detail, MUTED)?;
    }

    Ok(())
}
/// Paints four-slot `ui` state and current-Pico `diagnostics` into the 320x240
/// clip of `target`.
///
/// Confirmation/pending status is presentation only; no slot
/// is loaded, saved or erased. Returns `Ok(())` or the first draw error with
/// prior pixels retained; `CaptureUi` guarantees its selected index is in range.
///
/// # Errors
///
/// Return the first target error. Pixels already drawn remain visible.
///
/// # Examples
///
/// A target failing on its first pixel stops the directory render.
///
/// ```rust
/// use dashboard_core::discovery::capture_ui::CaptureUi;
/// use dashboard_core::discovery::{ProbeDiagnostics, render_slots};
/// # use embedded_graphics::pixelcolor::Rgb565;
/// # use embedded_graphics::prelude::{DrawTarget, OriginDimensions, Pixel, Size};
/// # /// Simulates a display link that fails on the first write.
/// # struct Offline;
/// # impl OriginDimensions for Offline {
/// #     /// Return the actual panel dimensions.
/// #     #[inline]
/// #     fn size(&self) -> Size { Size::new(320, 240) }
/// # }
/// # impl DrawTarget for Offline {
/// #     type Color = Rgb565;
/// #     type Error = &'static str;
/// #
/// #     /// Returns unit on empty input.
/// #     ///
/// #     /// # Errors
/// #     /// Reject the first nonempty batch of `pixels`.
/// #     #[inline]
/// #     fn draw_iter<I>(
/// #         &mut self,
/// #         pixels: I,
/// #     ) -> Result<(), Self::Error>
/// #     where
/// #         I: IntoIterator<Item = Pixel<Self::Color>>,
/// #     {
/// #         if pixels.into_iter().next().is_some() {
/// #             Err("offline")
/// #         } else {
/// #             Ok(())
/// #         }
/// #     }
/// # }
/// let directory = CaptureUi::new();
/// assert_eq!(
///     render_slots(&mut Offline, &directory, ProbeDiagnostics::default()),
///     Err("offline"),
///     "report the failed draw"
/// );
/// ```
#[inline]
pub fn render_slots<D>(
    target: &mut D,
    ui: &capture_ui::CaptureUi,
    diagnostics: ProbeDiagnostics,
) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Rgb565>,
{
    use capture_ui::{Operation, Screen as CaptureScreen};
    let mut scratch = String::new();
    capture_header(target, "CAPTURE SLOTS", diagnostics, &mut scratch)?;
    let mut clipped = target.clipped(&Rectangle::new(Point::zero(), Size::new(320, 240)));
    let display = &mut clipped;
    let screen = ui.screen();
    let status = match screen {
        CaptureScreen::ConfirmOverwrite => "Replace saved capture?",
        CaptureScreen::ConfirmReset => "Erase this slot and ALL its saved data?",
        CaptureScreen::Busy(Operation::Refresh) => "Loading slot directory...",
        CaptureScreen::Busy(Operation::Load) => "Reading selected capture...",
        CaptureScreen::Busy(Operation::Save) => "Saving frozen evidence; please wait...",
        CaptureScreen::Busy(Operation::Reset) => "Erasing selected slot; please wait...",
        CaptureScreen::Error(error) => ui_error(error, ui.pending().is_some()),
        _ if ui.pending().is_some() => "Operation still running; please wait",
        _ if matches!(
            ui.slots().get(usize::from(ui.selected())),
            Some(&capture_ui::Slot::SavedBlocked { generation: _ })
        ) =>
        {
            "Readable save; export before erasing this slot"
        }
        CaptureScreen::Live | CaptureScreen::Slots | CaptureScreen::Saved => "Four saves survive USB power off",
    };
    text(
        display,
        10,
        61,
        status,
        if screen == CaptureScreen::Error(capture_ui::UiError::ConfirmationExpired) {
            MUTED
        } else {
            RED
        },
    )?;
    slot_rows(display, ui, &mut scratch)?;
    rect(display, 0, 204, 320, 36, PANEL)?;
    let confirm = matches!(screen, CaptureScreen::ConfirmOverwrite | CaptureScreen::ConfirmReset);
    text(
        display,
        8,
        206,
        if confirm {
            "Click/Hold A 2s: confirm  Y: cancel (10s)"
        } else if ui.pending().is_some() {
            "Y: leave view; storage finishes safely"
        } else if matches!(screen, CaptureScreen::Error(_)) {
            "Y: back to slots before retrying"
        } else {
            "A/B: slot Click/Hold A 2s: open X: save/reset"
        },
        WHITE,
    )?;
    text(display, 8, 217, "Y: back  Hold X 2s: refresh slot directory", MUTED)?;
    text(display, 8, 228, "Hold Y 2s: recover scan; saves retained", MUTED)
}
/// Draw the selected `probe` screen, with ages relative to `now_ms` milliseconds.
///
/// Returns unit after all text and fills reach `display` through the supplied `scratch` lane.
///
/// # Errors
///
/// Return the first target error with earlier writes retained.
#[inline]
fn live_body<D>(
    display: &mut D,
    probe: &Probe,
    now_ms: u64,
    scratch: &mut String<50>,
) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Rgb565>,
{
    if probe.state().screen == Screen::CollectionConfirm {
        page_rows(display, 0, |emit| confirmation_lines(probe, emit))?;
    } else if probe.state().screen == Screen::List {
        let devices = probe.state().catalog.devices();
        let selected = probe.state().selected.min(devices.len().saturating_sub(1));
        let start = selected & !3_usize;
        if devices.is_empty() {
            let (message, action) = empty_copy(probe.state().phase);
            text(display, 14, 94, message, WHITE)?;
            text(display, 14, 112, action, MUTED)?;
        }
        for ((row, device), top) in devices
            .iter()
            .enumerate()
            .skip(start)
            .take(4)
            .zip((76_i32..).step_by(31))
        {
            // The live frame was cleared before the header and list were drawn.
            if row == selected {
                rect(display, 6, top, 308, 30, PANEL)?;
                rect(display, 6, top, 3, 30, RED)?;
            }
            let name = device.name();
            let label = if name.is_empty() { "Unnamed device" } else { &name };
            font_text(display, Point::new(14, top.saturating_add(1)), label, WHITE, &FONT_7X13)?;
            text(
                display,
                14,
                top.saturating_add(16),
                line_into(
                    scratch,
                    format_args!(
                        "{} {} {}s",
                        device.peer.to_string().as_str(),
                        rssi(device.rssi).as_str(),
                        Duration::from_millis(device.age_ms(now_ms)).as_secs()
                    ),
                ),
                MUTED,
            )?;
        }
    } else {
        let pages = page_count(probe);
        let page = probe.state().page.min(pages.saturating_sub(1));
        text(
            display,
            10,
            75,
            line_into(
                scratch,
                format_args!(
                    "{}  {}/{}",
                    if probe.selected_device().is_none() {
                        "SCAN DIAGNOSTICS"
                    } else if matches!(probe.state().request.action, Action::Collect(_)) {
                        "ADAPTER + ECU READS"
                    } else if gatt_requested(probe) && probe.state().identity_mode {
                        "GATT + ADAPTER IDENTITY"
                    } else if gatt_requested(probe) {
                        "ADVERTISEMENT + GATT"
                    } else {
                        "ADVERTISEMENT"
                    },
                    page.saturating_add(1),
                    pages
                ),
            ),
            RED,
        )?;
        page_rows(display, page, |emit| details(probe, now_ms, emit))?;
    }

    Ok(())
}
/// Draws the same RGB565 scene for host screenshots and the hardware framebuffer.
///
/// Paints immutable `probe` into the 320x240 clip of `target`, using monotonic
/// boot-relative `now_ms` for the 200ms spinner and evidence ages. Selection and
/// page are defensively clamped. Returns `Ok(())` or the first drawing error
/// after partial writes; rendering never advances state or initiates radio I/O.
///
/// # Errors
///
/// Return the first target error. Pixels already drawn remain visible.
///
/// # Examples
///
/// A disconnected target rejects the first write even with an empty catalogue.
///
/// ```rust
/// use dashboard_core::discovery::{Probe, render};
/// # use embedded_graphics::pixelcolor::Rgb565;
/// # use embedded_graphics::prelude::{DrawTarget, OriginDimensions, Pixel, Size};
/// # /// Simulates a display link that fails on the first write.
/// # struct Offline;
/// # impl OriginDimensions for Offline {
/// #     /// Return the actual panel dimensions.
/// #     #[inline]
/// #     fn size(&self) -> Size { Size::new(320, 240) }
/// # }
/// # impl DrawTarget for Offline {
/// #     type Color = Rgb565;
/// #     type Error = &'static str;
/// #
/// #     /// Returns unit on empty input.
/// #     ///
/// #     /// # Errors
/// #     /// Reject the first nonempty batch of `pixels`.
/// #     #[inline]
/// #     fn draw_iter<I>(
/// #         &mut self,
/// #         pixels: I,
/// #     ) -> Result<(), Self::Error>
/// #     where
/// #         I: IntoIterator<Item = Pixel<Self::Color>>,
/// #     {
/// #         if pixels.into_iter().next().is_some() {
/// #             Err("offline")
/// #         } else {
/// #             Ok(())
/// #         }
/// #     }
/// # }
/// let probe = Probe::new();
/// assert_eq!(
///     render(&mut Offline, &probe, 0),
///     Err("offline"),
///     "failed initial clear"
/// );
/// ```
#[inline]
pub fn render<D>(
    target: &mut D,
    probe: &Probe,
    now_ms: u64,
) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Rgb565>,
{
    let state = probe.state();
    let mut scratch = String::new();
    {
        let mut clipped = target.clipped(&Rectangle::new(Point::zero(), Size::new(320, 240)));
        let display = &mut clipped;
        display.clear(BG)?;
        rect(display, 0, 0, 320, 3, RED)?;
        let title = if state.collection_enabled {
            "NGM COLLECT"
        } else if state.identity_mode {
            "NGM INFO"
        } else {
            "BLE PROBE"
        };
        font_text(display, Point::new(10, 7), title, WHITE, &FONT_9X15)?;
        let active = !matches!(state.phase, RadioPhase::Paused | RadioPhase::Fault);
        let spin = if active {
            match now_ms.checked_div(200).map(|phase| phase & 3) {
                Some(0) => "|",
                Some(1) => "/",
                Some(2) => "-",
                Some(3) => "\\",
                Some(_) | None => " ",
            }
        } else {
            " "
        };
        text(
            display,
            112,
            10,
            line_into(&mut scratch, format_args!("{spin} {:?}", state.phase)),
            WHITE,
        )?;
    }
    telemetry(target, state.diagnostics, &mut scratch)?;
    let mut clipped = target.clipped(&Rectangle::new(Point::zero(), Size::new(320, 240)));
    let display = &mut clipped;
    text(
        display,
        10,
        49,
        if state.screen == Screen::Details
            && let Some(peer) = probe.selected_device()
        {
            line_into(
                &mut scratch,
                format_args!("{} / {}", peer.peer.to_string().as_str(), peer.peer.kind_label()),
            )
        } else {
            let peer_count = state.catalog.devices().len();
            line_into(
                &mut scratch,
                format_args!(
                    "{}/{} peers lost:{} full:{}",
                    state.selected.saturating_add(1).min(peer_count),
                    peer_count,
                    state.dropped_reports,
                    state.catalog.overflow_reports()
                ),
            )
        },
        MUTED,
    )?;
    text(
        display,
        10,
        61,
        line_into(
            &mut scratch,
            format_args!("{} HCIbad:{}", status_copy(probe), state.malformed_reports),
        ),
        if state.error == ProbeError::None && state.fault_latch.category() == ErrorLatch::None {
            MUTED
        } else {
            RED
        },
    )?;
    live_body(display, probe, now_ms, &mut scratch)?;
    rect(display, 0, 204, 320, 36, PANEL)?;
    let hints = control_hints(probe, now_ms);
    text(display, 8, 206, hints[0], WHITE)?;
    text(display, 8, 217, hints[1], MUTED)?;
    text(
        display,
        8,
        228,
        if state.collection_enabled && state.screen != Screen::CollectionConfirm {
            "Hold B/X/Y 2s: ECU reads / slots / recover"
        } else if state.encoder_connected {
            "Hold X 2s: slots | Hold Y 2s: recover"
        } else {
            "Hold X/Y 2s: slots/recover | NO ENCODER"
        },
        if state.encoder_connected { MUTED } else { RED },
    )
}

/// Emits at most ten confirmation rows for selected `probe` into `emit`.
/// Copy identifies active traffic and exact routing; no command is created or confirmed.
fn confirmation_lines(
    probe: &Probe,
    emit: &mut EvidenceLines<'_>,
) {
    if probe.collection_confirmation().is_none() {
        emit.text("ECU READ CONFIRMATION EXPIRED");
        emit.text("No collection request was started");
        emit.text("Click is ignored until you leave this screen");
        emit.text("Y returns to the device list");
        emit.text("Hold B 2s to request a new confirmation");
        return;
    }
    emit.text("CONFIRM ECU READ COLLECTION");
    if let Some(device) = probe.selected_device() {
        emit_row!(
            emit,
            "Peer {} / {}",
            device.peer.to_string().as_str(),
            if device.peer.random { "R" } else { "P" }
        );
        let name = device.name();
        emit.text(if name.is_empty() { "Name unavailable" } else { &name });
    }
    emit.text("This sends active CAN traffic to the ECU");
    emit.text("28 fixed reads / 500k / 7E0 -> 7E8");
    emit.text("No writes or unlock; no session change");
    emit.text("Stops unless default session is observed");
    emit.text("Close other diagnostic apps before confirming");
    emit.text("Raw results retained; no automatic retry");
    emit.text("Confirmation expires after 15 seconds");
}

#[cfg(test)]
/// Pixel parity, evidence preservation, pagination and truthful recovery-copy regressions.
mod tests {
    use core::cell::Cell;
    use core::fmt;

    use super::*;
    use crate::ble::canyonero;
    use crate::discovery::*;
    extern crate alloc;
    use self::alloc::format;
    use self::alloc::string::String as Message;
    use self::alloc::vec::Vec;
    use crate::ble::session::fixture_checks::{Checked as _, check, check_eq};

    /// Ordered pixel trace for comparing page output and injecting a display failure.
    #[derive(Default)]
    struct Trace {
        /// Pixels accepted before the first failed call.
        pixels: Vec<Pixel<Rgb565>>,
        /// Fail at or after this many accepted pixels, or accept every draw.
        limit: Option<usize>,
        /// Draw attempts after reaching the limit, including the first failed draw.
        failures: usize,
    }

    impl OriginDimensions for Trace {
        /// Returns the fixed landscape utility viewport in pixels.
        fn size(&self) -> Size { Size::new(320, 240) }
    }

    impl DrawTarget for Trace {
        /// The real panel's colour format.
        type Color = Rgb565;
        /// Identifies an injected target failure.
        type Error = &'static str;

        /// Accepts `pixels` in order until the configured limit. Returns unit on success.
        ///
        /// # Errors
        /// Fails on the first excess pixel, retaining earlier output.
        fn draw_iter<I>(
            &mut self,
            pixels: I,
        ) -> Result<(), Self::Error>
        where
            I: IntoIterator<Item = Pixel<Self::Color>>,
        {
            for pixel in pixels {
                if self.limit.is_some_and(|limit| self.pixels.len() >= limit) {
                    self.failures = self.failures.saturating_add(1);
                    return Err("display");
                }
                self.pixels.push(pixel);
            }
            Ok(())
        }
    }

    /// Compares the exact foreground pixels from each bounded `visit` page with the
    /// independently sliced, unpaginated strings, including an out-of-range page.
    ///
    /// # Errors
    /// Returns a count, layout, glyph, clipping or draw failure.
    fn check_pages(visit: impl Fn(&mut EvidenceLines<'_>)) -> Result<(), Message> {
        let mut rows = Vec::<Message>::new();
        visit(&mut EvidenceLines::new(Some(&mut |row| rows.push(row.into()))));
        let mut counted = EvidenceLines::new(None);
        visit(&mut counted);
        check_eq!(counted.count, rows.len());
        for (page, group) in rows.chunks(LINES).enumerate() {
            let mut reference = Trace::default();
            for (row, top) in group.iter().zip((88_i32..198_i32).step_by(11)) {
                text(&mut reference, 10, top, row, WHITE).checked()?;
            }
            let mut display = Trace::default();
            page_rows(&mut display, page, &visit).checked()?;
            check_eq!(display.pixels, reference.pixels, "page {page}");
        }
        let mut beyond = Trace::default();
        page_rows(&mut beyond, usize::MAX, visit).checked()?;
        check!(beyond.pixels.is_empty());
        Ok(())
    }

    /// Empty evidence, malformed fields, all property masks and a partial last
    /// page must keep row order. Display failure stops the first affected page.
    ///
    /// # Errors
    /// Returns a pixel mismatch or swallowed/repeated display failure.
    #[test]
    fn every_evidence_page_matches_the_complete_stream() -> Result<(), Message> {
        let mut state = probe();
        let selected = state.selected_device().checked()?.peer;
        state.state_mut().catalog.observe(Advertisement::new(
            selected,
            ReportKind::ScanResponse,
            -128,
            &[5, 9, 0xFF, 0, b'A', b'z', 4, 3, 0x0A, 0x18, 1, 12, 9],
            1,
        ));
        check_pages(|emit| details(&state, 0, emit))?;
        check_pages(|emit| details(&Probe::new(), u64::MAX, emit))?;
        check_pages(|emit| {
            for mask in 0..=u8::MAX {
                emit.properties(mask);
            }
            emit.printable(&[]);
            emit.printable(&[0xFF; 63]);
            hex(&[0xAA; 49], emit);
        })?;
        let mut failed = Trace {
            limit: Some(5),
            ..Trace::default()
        };
        check_eq!(
            page_rows(&mut failed, 1, |emit| details(&state, 2, emit)),
            Err("display")
        );
        check_eq!(failed.failures, 1);
        check_eq!(failed.pixels.len(), 5);
        Ok(())
    }

    /// Checks the background, focused stripe and panel after a full screen redraw.
    ///
    /// # Errors
    /// Returns a stale focus or incomplete-clear mismatch for `trace` at each
    /// visible row from `first_y`, using `height` pixels and zero-based `focus`.
    fn check_focus(
        trace: &Trace,
        first_y: i32,
        height: i32,
        focus: usize,
    ) -> Result<(), Message> {
        check_eq!(trace.pixels.iter().filter(|pixel| pixel.1 == BG).count(), 76_800);
        check!(trace.pixels.iter().take(76_800).all(|pixel| pixel.1 == BG));
        for (row, top) in (0_usize..4).zip((first_y..).step_by(usize::try_from(height.saturating_add(1)).checked()?)) {
            for (left, color) in [(6_i32, RED), (9_i32, PANEL), (313_i32, PANEL)] {
                let point = Point::new(left, top.saturating_add(height.saturating_sub(1)));
                let actual = trace.pixels.iter().rev().find(|pixel| pixel.0 == point).checked()?;
                check_eq!(actual.1, if row == focus { color } else { BG });
            }
        }
        Ok(())
    }

    /// Exercise all selections, a short last page and the four-slot directory.
    ///
    /// # Errors
    /// Returns the first selection, status, paint or clear mismatch.
    #[test]
    fn each_list_and_slot_focus_survives_full_page_changes() -> Result<(), Message> {
        use capture_ui::{CaptureUi, Completion, Context, Input as Gesture, SaveAvailability, Slot};
        let mut state = Probe::new();
        let mut trace = Trace::default();
        for id in 0_u8..7 {
            state.state_mut().catalog.observe(Advertisement::new(
                Peer {
                    address: [id; 6],
                    random: false,
                },
                ReportKind::Connectable,
                -100,
                if id == 0 {
                    &[5, 9, b'L', b'o', b'n', b'g']
                } else {
                    &[2, 9, b'S']
                },
                0,
            ));
        }
        for selected in 0..7 {
            state.state_mut().selected = selected;
            trace.pixels.clear();
            render(&mut trace, &state, 2).checked()?;
            check_focus(&trace, 76, 30, selected & 3)?;
        }
        let mut ui = CaptureUi::new();
        let context = Context {
            save: SaveAvailability::Ready,
            revision: 1,
        };
        check_eq!(
            ui.input(Gesture::XHold, 0, context),
            Some(capture_ui::Action::Refresh { id: 1 })
        );
        let slots = [
            Slot::SavedBlocked { generation: u64::MAX },
            Slot::Empty,
            Slot::Corrupt,
            Slot::Unsupported,
        ];
        check!(ui.complete(1, Completion::listed(slots, [None; 4])));
        for selected in 0..4 {
            check_eq!(usize::from(ui.selected()), selected);
            trace.pixels.clear();
            render_slots(&mut trace, &ui, ProbeDiagnostics::default()).checked()?;
            check_focus(&trace, 78, 29, selected)?;
            check_eq!(ui.input(Gesture::Turn(1), 2, context), None);
        }
        Ok(())
    }

    /// Saved capture pixels below the live header stay frozen across changed
    /// diagnostics. Unknown work or memory must remain distinct from zero.
    ///
    /// # Errors
    /// Returns an encoding, decode, drawing or diagnostics mismatch.
    #[test]
    fn saved_lease_reborrows_body_with_fresh_work_and_memory_headers() -> Result<(), Message> {
        let build = capture::BuildIdentity {
            source_digest: [0; 32],
            source_identity_available: false,
            cpu_hz: 150_000_000,
            spi_hz: 37_500_000,
            profile: capture::BuildProfile::Stock,
        };
        let mut bytes = [0; 8192];
        let mut codec = capture::Decoder::new();
        let len = codec.encode(&probe(), build, 10, &mut bytes).checked()?;
        let mut saved = capture::SavedLease::new(&mut codec, &mut bytes);
        check!(saved.admit(len).checked()? > 1);
        let empty = MemoryUse { used: 0, total: 0x8000 };
        let invalid = MemoryUse {
            used: 0x8001,
            total: 0x8000,
        };
        let unknown = ProbeDiagnostics::default();
        let zero = ProbeDiagnostics {
            work: [Some(0), Some(0)],
            ram: Some(empty),
            stacks: [Some(empty); 2],
            ..unknown
        };
        let measured = ProbeDiagnostics {
            work: [Some(1000), Some(891)],
            ram: Some(MemoryUse {
                used: 401_280,
                total: 0x0008_0000,
            }),
            stacks: [
                Some(MemoryUse {
                    used: 8192,
                    total: 0x8000,
                }),
                None,
            ],
            ..unknown
        };
        let rejected = ProbeDiagnostics {
            work: [Some(1001), Some(u16::MAX)],
            ram: Some(invalid),
            stacks: [Some(invalid); 2],
            ..unknown
        };
        let mut reference = Trace::default();
        render_saved(&mut reference, &saved.view().checked()?, 0, 0, unknown).checked()?;
        for live in [zero, measured, rejected, unknown] {
            let mut observed = Trace::default();
            render_saved(&mut observed, &saved.view().checked()?, 0, 0, live).checked()?;
            check_eq!(observed.pixels == reference.pixels, live == unknown || live == rejected);
            let frozen = |pixel: &&Pixel<Rgb565>| !(25_i32..47_i32).contains(&pixel.0.y);
            check!(
                observed
                    .pixels
                    .iter()
                    .filter(frozen)
                    .eq(reference.pixels.iter().filter(frozen))
            );
        }
        Ok(())
    }

    /// Reversals at a clamped end must move immediately, even after evidence
    /// shrinks or a queued recovery returns to the list.
    ///
    /// # Errors
    /// Returns an unexpected page, screen, radio action or missing peer.
    #[test]
    fn live_page_clamps_after_each_edge_and_recovery() -> Result<(), Message> {
        let mut state = probe();
        begin_inspection(&mut state)?;
        let last = page_count(&state).checked_sub(1).checked()?;
        check!(last > 1);
        for (delta, expected) in [
            (i32::MAX, last),
            (-1_i32, last.saturating_sub(1)),
            (i32::MIN, 0),
            (-1_i32, 0),
            (1_i32, 1),
        ] {
            check_eq!(state.input(Input::Rotate(delta), 1), None);
            state.clamp_live_page();
            check_eq!(state.state().page, expected);
        }
        state.state_mut().page = last;
        state.state_mut().catalog = Catalog::new();
        check_eq!(state.input(Input::Rotate(0), 2), None);
        state.clamp_live_page();
        check!(state.state().page < last);
        check_eq!(
            state.input(Input::Recover, 3).map(|request| request.action),
            Some(Action::Scan(true))
        );
        check_eq!(state.state().screen, Screen::List);
        check_eq!(state.state().page, 0);
        Ok(())
    }

    /// A formatter may fail after writing a valid prefix; drawing retains that exact prefix.
    struct Partial;
    impl fmt::Display for Partial {
        /// Writes a literal prefix to `f`, then returns the formatter's deliberate error.
        fn fmt(
            &self,
            f: &mut fmt::Formatter<'_>,
        ) -> fmt::Result {
            f.write_str("partial")?;
            Err(fmt::Error)
        }
    }

    /// Formatting into a reused lane clears prior text and retains the original UTF-8/error prefix rules.
    ///
    /// # Errors
    ///
    /// Return the first mismatch or failed fixture operation with its source location.
    #[test]
    fn reused_line_lane_preserves_prefixes_and_replaces_prefilled_text() -> Result<(), Message> {
        let mut scratch = String::<50>::try_from("old row that must disappear").checked()?;
        check_eq!(format_lane(&mut scratch, format_args!("{Partial}")), Err("partial"));
        check_eq!(format_lane(&mut scratch, format_args!("complete")), Ok("complete"));
        check_eq!(line_into(&mut scratch, format_args!("{}", "new")), "new");
        check_eq!(line_into(&mut scratch, format_args!("")), "");
        let prefix = "123456789012345678901234567890123456789012345678901";
        let suffix = "\u{e9}";
        check_eq!(
            line_into(&mut scratch, format_args!("{}{suffix}", prefix.get(..48).checked()?)),
            "123456789012345678901234567890123456789012345678\u{e9}"
        );
        check_eq!(
            line_into(&mut scratch, format_args!("{}{suffix}", prefix.get(..49).checked()?)),
            prefix.get(..49).checked()?
        );
        check_eq!(line_into(&mut scratch, format_args!("{prefix}")), "");
        check_eq!(
            line_into(&mut scratch, format_args!("head:{Partial} tail")),
            "head:partial"
        );
        check_eq!(
            line_into(&mut scratch, format_args!("{} {}", i64::MIN, u64::MAX)),
            "-9223372036854775808 18446744073709551615"
        );
        Ok(())
    }

    /// Scratch reuse preserves hostile-byte replacement, truncation, empty rows and count-only parity.
    ///
    /// # Errors
    ///
    /// Return the first mismatch or failed fixture operation with its source location.
    #[test]
    fn printable_rows_preserve_every_byte_and_reset_between_callbacks() -> Result<(), Message> {
        let bytes: Vec<u8> = (0..=u8::MAX).collect();
        let mut inputs: Vec<&[u8]> = bytes.chunks(50).collect();
        inputs.extend([&b""[..], &b"\0\n\r\x7F\x80\xFF !~"[..], bytes.as_slice(), &b"short"[..]]);
        let mut rows = Vec::<Message>::new();
        let mut sink = |row: &str| rows.push(row.into());
        let mut emit = EvidenceLines::new(Some(&mut sink));
        let mut count = EvidenceLines::new(None);
        for input in &inputs {
            emit.printable(input);
            count.printable(input);
        }
        check_eq!(emit.count, inputs.len());
        check_eq!(count.count, inputs.len());
        for (input, row) in inputs.into_iter().zip(rows) {
            let expected: Message = input
                .iter()
                .take(50)
                .map(|&byte| {
                    if byte.is_ascii_graphic() || byte == b' ' {
                        char::from(byte)
                    } else {
                        '?'
                    }
                })
                .collect();
            check_eq!(row, expected);
        }
        Ok(())
    }

    /// The compact list label retains every signed octet and keeps absence distinct from zero.
    ///
    /// # Errors
    ///
    /// Return the first mismatch or failed fixture operation with its source location.
    #[test]
    fn compact_rssi_label_preserves_signed_range_and_absence() -> Result<(), Message> {
        check_eq!(rssi(None).as_str(), "RSSI?");
        for value in i8::MIN..=i8::MAX {
            check_eq!(rssi(Some(value)).as_str(), format!("{value}dBm"));
        }
        check_eq!(rssi(Some(i8::MIN)).as_str(), "-128dBm");
        check_eq!(rssi(Some(0)).as_str(), "0dBm");
        check_eq!(rssi(Some(i8::MAX)).as_str(), "127dBm");
        Ok(())
    }
    /// Row overflow keeps complete UTF-8 writes only; the reusable sink clears old text.
    ///
    /// # Errors
    ///
    /// Return the first mismatch or failed fixture operation with its source location.
    #[test]
    fn formatted_rows_keep_utf8_prefixes_and_reset_after_overflow() -> Result<(), Message> {
        let prefix = "123456789012345678901234567890123456789012345678901";
        let suffix = "\u{e9}";
        check_eq!(
            line(format_args!("{}{suffix}", prefix.get(..48).checked()?)).as_str(),
            "123456789012345678901234567890123456789012345678\u{e9}"
        );
        check_eq!(
            line(format_args!("{}{suffix}", prefix.get(..49).checked()?)).as_str(),
            prefix.get(..49).checked()?
        );
        check!(line(format_args!("{prefix}")).is_empty());

        let mut rows = Vec::<Message>::new();
        let mut sink = |row: &str| rows.push(row.into());
        let mut emit = EvidenceLines::new(Some(&mut sink));
        emit_row!(emit, "{}{suffix}", prefix.get(..49).checked()?);
        emit_row!(emit, "{prefix}");
        emit_row!(emit, "{} {}", i64::MIN, u64::MAX);
        check_eq!(emit.count, 3);
        check_eq!(
            rows,
            [
                "1234567890123456789012345678901234567890123456789",
                "",
                "-9223372036854775808 18446744073709551615",
            ]
        );
        Ok(())
    }

    /// Confirmation sends no radio request and maximal evidence keeps each number within the 50-character lane.
    ///
    /// # Errors
    ///
    /// Return the first mismatch or failed fixture operation with its source location.
    #[test]
    fn collection_rows_and_confirmation_are_bounded_and_explicit() -> Result<(), Message> {
        use crate::ble::canyonero::collection::{Command, ReadStatus, SendState, Submission};
        use crate::ble::canyonero::reads::ReadId;
        let mut state = probe();
        state.state_mut().collection_enabled = true;
        state.state_mut().identity_mode = true;
        state.state_mut().phase = RadioPhase::Scanning;
        check_eq!(state.input(Input::Collect, 0), None);
        check_eq!(state.state().screen, Screen::CollectionConfirm);
        check_eq!(state.state().request, Request::INITIAL);
        let mut rows = Vec::<Message>::new();
        confirmation_lines(
            &state,
            &mut EvidenceLines::new(Some(&mut |entry| rows.push(entry.into()))),
        );
        check!(rows.iter().any(|entry| entry.contains("active CAN traffic")));
        check!(rows.iter().any(|entry| entry.contains("7E0 -> 7E8")));
        check!(rows.iter().any(|entry| entry.contains("no session change")));
        check_eq!(
            control_hints(&state, 0),
            [
                "Click/Hold A 2s: Confirm ECU reads",
                "Y: Cancel / no collection request"
            ]
        );
        state.expire_collection(15_000);
        rows.clear();
        confirmation_lines(
            &state,
            &mut EvidenceLines::new(Some(&mut |entry| rows.push(entry.into()))),
        );
        check!(rows.iter().any(|entry| entry.contains("EXPIRED")));
        check!(control_hints(&state, 15_000)[0].contains("expired"));
        let mut metadata = *collection::Evidence::new(u64::MAX).summary();
        metadata.adapter_mv = Some(u16::MAX);
        metadata.last_submission = Some(Submission {
            command: Command::FlowControl(ReadId::ChargeActuatorAcknowledgment),
            state: SendState::InFlightUnknown,
            attempted_at_ms: Some(u64::MAX),
            completed_at_ms: None,
        });
        collection_view::summary(
            &metadata,
            Counts::default,
            &mut EvidenceLines::new(Some(&mut |entry| rows.push(entry.into()))),
        );
        for id in ReadId::ALL {
            collection_view::row(
                collection::RowRef::new(
                    id,
                    [Some(u64::MAX); 3],
                    Some(ReadStatus::Negative(255)),
                    3,
                    67,
                    &[0xAB; 67],
                ),
                &mut EvidenceLines::new(Some(&mut |entry| rows.push(entry.into()))),
            );
        }
        check!(rows.iter().all(|entry| entry.is_ascii() && entry.len() <= 50));
        check!(
            rows.iter()
                .any(|entry| entry == "Local completion: 18446744073709551615 ms")
        );
        check!(
            rows.iter()
                .any(|entry| entry == "Adapter supply: 65535 mV / not ECU voltage")
        );
        check!(rows.iter().any(|entry| entry == "Last command: CTS for 2065"));
        check_eq!(
            state.state().request,
            Request::INITIAL,
            "rendering must never authorize traffic"
        );
        Ok(())
    }
    /// An OPEN timeout shows zero actual attempts and no SDU on the first live and saved pages.
    ///
    /// # Errors
    /// Returns an admission, export or rendering mismatch for the synthetic exchange.
    #[test]
    fn collection_timeout_first_page_survives_saving() -> Result<(), Message> {
        use crate::ble::canyonero::collection::{Command, Error, SendState, Submission};
        use crate::ble::canyonero::trace::{Step, Trace};
        use crate::discovery::collection::Update;
        let mut state = probe();
        begin_inspection(&mut state)?;
        state.state_mut().request.action = Action::Collect(state.selected_device().checked()?.peer);
        state.state_mut().identity_mode = true;
        state.state_mut().collection_enabled = true;
        state.state_mut().phase = RadioPhase::Discovering;
        let evidence = &mut state.state_mut().inspection.collection;
        check!(evidence.start(1));
        let active = evidence.as_mut().checked()?;
        check!(active.apply(Update::Voltage {
            millivolts: 13_712,
            at_ms: 2
        }));
        let mut trace = Trace::new();
        trace.step = Step::Receive;
        trace.ready_ms = Some(0);
        trace.sent_ms = Some(1);
        trace.stopped_ms = Some(5000);
        trace.last_ms = Some(5000);
        trace.prepared = 2;
        check!(active.apply(Update::Trace(trace)));
        check!(active.apply(Update::End {
            at_ms: 5010,
            completed: false,
            fault: Some(Error::Timeout),
            cleanup: canyonero::CleanupOutcome::Clean,
            last_submission: Some(Submission {
                command: Command::Open,
                state: SendState::LocallyComplete,
                attempted_at_ms: Some(2),
                completed_at_ms: Some(3),
            }),
        }));
        let mut bytes = [0; 8192];
        let build = capture::BuildIdentity {
            source_digest: [0; 32],
            cpu_hz: 150_000_000,
            spi_hz: 37_500_000,
            profile: capture::BuildProfile::Stock,
            source_identity_available: false,
        };
        let len = capture::encode(&state, build, 5100, &mut bytes).checked()?;
        let mut decoder = capture::Decoder::new();
        let view = decoder.decode(bytes.get(..len).checked()?).checked()?;
        check_pages(|emit| details(&state, 5100, emit))?;
        check_pages(|emit| saved_details(&view, emit))?;
        let mut live = Vec::<Message>::new();
        let mut saved = Vec::<Message>::new();
        details(
            &state,
            5100,
            &mut EvidenceLines::new(Some(&mut |line| live.push(line.into()))),
        );
        saved_details(
            &view,
            &mut EvidenceLines::new(Some(&mut |line| saved.push(line.into()))),
        );
        let first = live.get(..LINES).checked()?;
        check_eq!(saved.get(..LINES).checked()?, first);
        check_eq!(
            first,
            [
                "ECU READ COLLECTION / raw evidence",
                "Failure: Timeout",
                "Last command: Open",
                "DIDs attempted 0/28 / replies 0 / positive 0",
                "Adapter supply: 13712 mV / not ECU voltage",
                "Stage: wait for SDU / last cmd 5000 ms",
                "OPEN ms from permit / -- = unavailable",
                "Credit ready 0 / local send 1",
                "First SDU -- / stopped at 5000",
                "OPEN SDUs 0 / prepared 2 / pool retries 0",
            ]
        );
        check_eq!(page_count(&state), live.len().div_ceil(LINES));
        check_eq!(saved_page_count(&view), saved.len().div_ceil(LINES));
        Ok(())
    }

    /// INFO image exposes candidate provenance and partial raw evidence without
    /// rendering standard-only success or changing its manual request.
    ///
    /// # Errors
    ///
    /// Return the first mismatch or failed fixture operation with its source location.
    #[test]
    fn identity_details_preserve_configured_candidate_and_partial_failure() -> Result<(), Message> {
        let mut state = probe();
        state.state_mut().identity_mode = true;
        begin_inspection(&mut state)?;
        state.state_mut().phase = RadioPhase::Paused;
        let mut evidence = identity::Evidence::new(0);
        evidence.metadata_mut().fault = Some(canyonero::Fault {
            stage: canyonero::Stage::OpeningCoc,
            reason: canyonero::Reason::Transport(canyonero::TransportFault {
                domain: canyonero::TransportDomain::L2cap,
                code: Some(2),
                partial_send: false,
            }),
            at_ms: 1,
        });
        state.state_mut().inspection.identity = Some(evidence);
        let rows = lines(&state);
        check!(
            rows.iter()
                .any(|entry| entry == "Candidate SPSM 129 / source configured")
        );
        check!(rows.iter().any(|entry| entry == "Discovered SPSM: unavailable"));
        check!(rows.iter().any(|entry| entry == "Transport domain: L2CAP"));
        check!(rows.iter().any(|entry| entry == "Transport code: 0x0002"));
        check!(control_hints(&state, 0)[0].contains("INFO"));
        check_eq!(state.state().request.revision, 2);
        Ok(())
    }
    /// Checks cursor advance and reference pixels for every printable ASCII glyph in three fonts.
    ///
    /// # Errors
    ///
    /// Return the first mismatch or failed fixture operation with its source location.
    #[test]
    fn single_line_glyph_rendering_matches_text_layout_for_all_printable_ascii() -> Result<(), Message> {
        use embedded_graphics::mock_display::MockDisplay;
        use embedded_graphics::text::Text;
        for (font, next_x) in [(&FONT_6X10, 10_i32), (&FONT_7X13, 11_i32), (&FONT_9X15, 13_i32)] {
            for byte in 32..=126 {
                let mut value = String::<1>::new();
                value.push(char::from(byte)).checked()?;
                let mut expected = MockDisplay::new();
                let mut actual = MockDisplay::new();
                let cursor =
                    Text::with_baseline(&value, Point::new(4, 7), MonoTextStyle::new(font, WHITE), Baseline::Top)
                        .draw(&mut expected);
                check_eq!(cursor, Ok(Point::new(next_x, 7)), "ASCII {byte}");
                font_text(&mut actual, Point::new(4, 7), &value, WHITE, font).checked()?;
                check_eq!(actual, expected, "ASCII {byte}");
            }
        }
        Ok(())
    }
    /// Counting and drawing visit identical rows, but counting must not invoke Display.
    ///
    /// # Errors
    ///
    /// Return the first mismatch or failed fixture operation with its source location.
    #[test]
    fn page_count_does_not_format_values_but_draw_emits_each_value() -> Result<(), Message> {
        /// Formatter side-effect witness for the no-format count traversal.
        struct Observed<'calls>(
            /// Number of Display invocations observed by the test.
            &'calls Cell<usize>,
        );
        impl fmt::Display for Observed<'_> {
            /// Increments the witness before writing to `f`. Returns the sink's
            /// formatting result; an error does not undo the observed call.
            fn fmt(
                &self,
                f: &mut fmt::Formatter<'_>,
            ) -> fmt::Result {
                self.0.set(self.0.get() + 1);
                f.write_str("observed")
            }
        }
        let calls = Cell::new(0);
        let mut count = EvidenceLines::new(None);
        count.text("heading");
        emit_row!(count, "{}", Observed(&calls));
        check_eq!(count.count, 2);
        check_eq!(calls.get(), 0);

        let mut rows = Vec::<Message>::new();
        let mut collect = |line: &str| rows.push(line.into());
        let mut draw = EvidenceLines::new(Some(&mut collect));
        draw.text("heading");
        emit_row!(draw, "{}", Observed(&calls));
        check_eq!(draw.count, count.count);
        check_eq!(calls.get(), 1);
        check_eq!(rows, ["heading", "observed"]);

        let mut visible = Vec::<Message>::new();
        let mut capture = |line: &str| visible.push(line.into());
        let mut page = EvidenceLines::page(1, &mut capture);
        let expressions = Cell::new(0_usize);
        let observe = || {
            expressions.set(expressions.get().saturating_add(1));
            Observed(&calls)
        };
        for index in 0_usize..32 {
            emit_row!(page, "{index} {}", observe());
        }
        check_eq!(page.count, 32);
        check_eq!(expressions.get(), 10);
        check_eq!(calls.get(), 11);
        check_eq!(visible.len(), 10);
        check_eq!(visible.first().checked()?, "10 observed");
        check_eq!(visible.last().checked()?, "19 observed");
        Ok(())
    }
    /// Covers all byte values, partial rows and malformed UUID lengths against independent hex formatting.
    ///
    /// # Errors
    ///
    /// Return the first mismatch or failed fixture operation with its source location.
    #[test]
    fn raw_hex_and_uuid_rows_preserve_all_byte_values_and_wire_order() -> Result<(), Message> {
        let bytes: Vec<u8> = (0..=255).collect();
        for length in [0, 1, 15, 16, 17, 31, 32, 255, 256] {
            let mut rows = Vec::<Message>::new();
            hex(
                bytes.get(..length).checked()?,
                &mut EvidenceLines::new(Some(&mut |line| rows.push(line.into()))),
            );
            let expected: Vec<_> = bytes
                .get(..length)
                .checked()?
                .chunks(16)
                .map(|chunk| {
                    chunk
                        .iter()
                        .map(|byte| format!("{byte:02X}"))
                        .collect::<Vec<_>>()
                        .join(" ")
                })
                .collect();
            check_eq!(rows, expected);
            let mut count = EvidenceLines::new(None);
            hex(bytes.get(..length).checked()?, &mut count);
            check_eq!(count.count, rows.len());
        }
        for len in [0, 2, 4, 16, 255] {
            let uuid = Uuid {
                bytes: [
                    0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF,
                ],
                len,
            };
            let mut expected = Message::new();
            for byte in uuid.bytes.iter().take(usize::from(len).min(16)).rev() {
                write!(expected, "{byte:02X}").checked()?;
            }
            let mut rows = Vec::<Message>::new();
            EvidenceLines::new(Some(&mut |line| rows.push(line.into()))).uuid(uuid);
            check_eq!(rows, [expected]);
        }
        Ok(())
    }
    /// Checks rounding, invalid/nonfinite markers, memory bounds and worst-case telemetry lane widths.
    ///
    /// # Errors
    ///
    /// Return the first mismatch or failed fixture operation with its source location.
    #[test]
    fn telemetry_values_are_bounded_and_invalid_is_not_zero() -> Result<(), Message> {
        for reading in [None, Some(f32::NAN), Some(f32::INFINITY), Some(-1.0)] {
            check_eq!(rate(reading).as_str(), "--");
        }
        check_eq!(rate(Some(19.875)).as_str(), "19.9");
        check_eq!(rate(Some(0.0)).as_str(), "0.0");
        check_eq!(rate(Some(19.94)).as_str(), "19.9");
        check_eq!(rate(Some(19.96)).as_str(), "20.0");
        check_eq!(rate(Some(999.99)).as_str(), "1000.0");
        check_eq!(rate(Some(f32::MAX)).as_str(), ">999");
        check_eq!(work(Some(1000)).as_str(), "100.0%");
        check_eq!(work(Some(1001)).as_str(), "--%");
        check_eq!(
            memory(Some(MemoryUse {
                used: 4097,
                total: 0x8000
            }))
            .as_str(),
            "5/32K"
        );
        for reading in [
            MemoryUse { used: 1, total: 0 },
            MemoryUse {
                used: 0x8001,
                total: 0x8000,
            },
            MemoryUse {
                used: 0,
                total: u32::MAX,
            },
        ] {
            check_eq!(memory(Some(reading)).as_str(), "--/--K");
        }
        // Worst supported values fit independent columns without clipping content.
        check!(
            line(format_args!(
                "FPS {} AVG {}",
                rate(Some(999.99)).as_str(),
                rate(Some(999.99)).as_str()
            ))
            .len()
                * 6
                <= 152
        );
        check!(
            line(format_args!(
                "W C0 {} C1 {}",
                work(Some(1000)).as_str(),
                work(Some(1000)).as_str()
            ))
            .len()
                * 6
                <= 144
        );
        let max = memory(Some(MemoryUse {
            used: 0x0008_0000,
            total: 0x0008_0000,
        }));
        check!(
            line(format_args!(
                "Static {} SP0 {} SP1 {}",
                max.as_str(),
                max.as_str(),
                max.as_str()
            ))
            .len()
                * 6
                <= 300
        );
        Ok(())
    }
    /// Expired advertisements suppress another Inspect without invalidating already retained GATT evidence.
    ///
    /// # Errors
    ///
    /// Return the first mismatch or failed fixture operation with its source location.
    #[test]
    fn old_advertisement_does_not_label_retained_gatt_as_stale() -> Result<(), Message> {
        let mut state = probe();
        begin_inspection(&mut state)?;
        state.state_mut().phase = RadioPhase::Paused;
        let hints = control_hints(&state, 30_001);
        check!(hints[0].contains("Advert old"));
        check!(!hints[0].contains("GATT stale"));
        check!(hints[1].contains("retained"));
        Ok(())
    }
    /// Checks observed MTU/stage/descriptor/read failure details survive formatting with exact identifiers.
    ///
    /// # Errors
    ///
    /// Return the first mismatch or failed fixture operation with its source location.
    #[test]
    fn link_stages_descriptor_and_exact_read_evidence_are_retained_in_lines() -> Result<(), Message> {
        let mut state = probe();
        begin_inspection(&mut state)?;
        state.state_mut().inspection.link = Some(LinkInfo {
            connected_at_ms: 123,
            connect_elapsed_ms: 456,
            interval_us: 30_000,
            latency: 4,
            supervision_timeout_us: 2_000_000,
            att_mtu: Some(247),
        });
        state.state_mut().inspection.stages = [true, true, false, false];
        state
            .state_mut()
            .inspection
            .descriptors
            .push(Descriptor {
                service_start: 1,
                characteristic_handle: 3,
                handle: 4,
                uuid: Uuid::from_wire(&[2, 0x29]).checked()?,
            })
            .checked()?;
        state
            .state_mut()
            .inspection
            .values
            .push(InfoValue {
                service_start: 1,
                handle: 3,
                uuid: 0x2A29,
                result: ReadResult::Protected,
                failure: Some(FailureReason::Att(5)),
                elapsed_ms: 55,
                value: Payload::new(&[]),
            })
            .checked()?;
        let rows = lines(&state);
        for expected in [
            "ATT MTU: 247 bytes",
            "Services: ended",
            "Descriptors: partial / not run",
            "DESCRIPTOR 0004 / characteristic 0003",
            "Read service 0001 / handle 0003",
            "Outcome: Protected / 55 ms",
            "Read error: ATT error 0x05",
        ] {
            check!(rows.iter().any(|row| row == expected), "missing {expected}");
        }
        Ok(())
    }
    /// Round-trips a capture with maximal counters and invalid-length raw data, then checks complete bounded rows.
    ///
    /// # Errors
    ///
    /// Return the first mismatch or failed fixture operation with its source location.
    #[test]
    fn saved_lines_preserve_extreme_numbers_raw_values_and_capture_provenance() -> Result<(), Message> {
        let mut state = probe();
        begin_inspection(&mut state)?;
        state
            .state_mut()
            .inspection
            .services
            .push(Service {
                start: 1,
                end: 9,
                uuid: Uuid::from_wire(&[0, 0x18]).checked()?,
            })
            .checked()?;
        state
            .state_mut()
            .inspection
            .characteristics
            .push(Characteristic {
                service_start: 1,
                declaration: 2,
                handle: 3,
                properties: 2,
                uuid: Uuid::from_wire(&[1, 0x2A]).checked()?,
            })
            .checked()?;
        state
            .state_mut()
            .inspection
            .descriptors
            .push(Descriptor {
                service_start: 1,
                characteristic_handle: 3,
                handle: 4,
                uuid: Uuid::from_wire(&[2, 0x29]).checked()?,
            })
            .checked()?;
        state
            .state_mut()
            .inspection
            .values
            .push(InfoValue {
                service_start: 1,
                handle: 3,
                uuid: 0x2A01,
                result: ReadResult::Ok,
                failure: None,
                elapsed_ms: u32::MAX,
                value: Payload::new(&[0xAB]),
            })
            .checked()?;
        state.state_mut().inspection.link = Some(LinkInfo {
            connected_at_ms: u64::MAX,
            connect_elapsed_ms: u32::MAX,
            interval_us: u32::MAX,
            latency: u16::MAX,
            supervision_timeout_us: u32::MAX,
            att_mtu: Some(517),
        });
        state.state_mut().dropped_reports = u32::MAX;
        state.state_mut().malformed_reports = u32::MAX;
        let mut bytes = [0; 8192];
        let len = capture::encode(
            &state,
            capture::BuildIdentity {
                source_digest: [0xFF; 32],
                cpu_hz: u32::MAX,
                spi_hz: u32::MAX,
                profile: capture::BuildProfile::Stock,
                source_identity_available: true,
            },
            u64::MAX,
            &mut bytes,
        )
        .checked()?;
        let mut decoder = capture::Decoder::new();
        let view = decoder.decode(bytes.get(..len).checked()?).checked()?;
        let mut rows = Vec::<Message>::new();
        saved_details(&view, &mut EvidenceLines::new(Some(&mut |line| rows.push(line.into()))));
        for expected in [
            "Captured at: 18446744073709551615 ms",
            "Connected at: 18446744073709551615 ms",
            "Interval: 4294967295 us / latency 65535",
            "CPU 4294967295 Hz / SPI 4294967295 Hz",
            "DESCRIPTOR 0004 / characteristic 0003",
            "Client configuration / not written",
            "Outcome: Ok / 4294967295 ms",
            "! Unexpected standard length; raw retained",
            "AB",
            "Reports dropped 4294967295 / malformed 4294967295",
        ] {
            check!(
                rows.iter().any(|row| row == expected),
                "missing or truncated {expected}"
            );
        }
        check_eq!(rows.iter().filter(|row| row.starts_with("FF FF FF")).count(), 2);
        check!(rows.iter().all(|row| row.is_ascii() && row.len() * 6 <= 300));
        check_eq!(saved_page_count(&view), rows.len().div_ceil(LINES));
        Ok(())
    }
    /// Only Scanning claims active listening; paused/fault states offer their distinct recovery paths.
    ///
    /// # Errors
    ///
    /// Return the first mismatch or failed fixture operation with its source location.
    #[test]
    fn empty_catalog_copy_matches_radio_state() -> Result<(), Message> {
        check!(empty_copy(RadioPhase::Scanning).0.starts_with("Listening"));
        for phase in [
            RadioPhase::Paused,
            RadioPhase::Fault,
            RadioPhase::Starting,
            RadioPhase::Stopping,
            RadioPhase::Connecting,
            RadioPhase::Discovering,
            RadioPhase::Disconnecting,
        ] {
            check!(!empty_copy(phase).0.contains("Listening"));
        }
        check!(empty_copy(RadioPhase::Paused).1.contains('Y'));
        check!(empty_copy(RadioPhase::Fault).1.contains("Automatic restart"));
        Ok(())
    }
    /// Status labels retain error codes/recovery clues and leave enough space for bounded header counters.
    ///
    /// # Errors
    ///
    /// Return the first mismatch or failed fixture operation with its source location.
    #[test]
    fn error_copy_preserves_code_and_explains_recovery() -> Result<(), Message> {
        for (error, code, clue) in [
            (ProbeError::Timeout, "Timeout", "deadline"),
            (ProbeError::Connect, "Connect", "retry"),
            (ProbeError::Capacity, "Capacity", "partial"),
            (ProbeError::InvalidPeer, "InvalidPeer", "rescan"),
            (ProbeError::Cleanup, "Cleanup", "restarting"),
        ] {
            let hint = error_copy(error);
            check!(hint.starts_with(code));
            check!(hint.contains(clue));
            check!(hint.len() + 18 <= 50);
        }
        Ok(())
    }
    /// Every property mask emits one bounded, ordered row, including zero after a
    /// full mask; count-only traversal never changes its existing scratch bytes.
    ///
    /// # Errors
    ///
    /// Return the first mismatch or failed fixture operation with its source location.
    #[test]
    fn property_rows_reuse_scratch_without_stale_labels() -> Result<(), Message> {
        let labels = ["Bcast", "R", "WriteCmd", "W", "Notify", "Indicate", "Signed", "Ext"];
        let mut rows = Vec::<Message>::new();
        let mut sink = |entry: &str| rows.push(entry.into());
        let mut emitted = EvidenceLines::new(Some(&mut sink));
        let mut counted = EvidenceLines::new(None);
        counted.scratch.push_str("unchanged").checked()?;
        for mask in (0..=u8::MAX).rev() {
            emitted.properties(mask);
            counted.properties(mask);
        }
        check_eq!(emitted.count, 256);
        check_eq!(counted.count, 256);
        check_eq!(counted.scratch.as_str(), "unchanged");
        for (index, row) in rows.iter().enumerate() {
            let mask = u8::MAX.checked_sub(u8::try_from(index).checked()?).checked()?;
            let actual: Vec<_> = row.split(' ').collect();
            if mask == 0 {
                check_eq!(actual, ["None"]);
            } else {
                check_eq!(actual.len(), usize::try_from(mask.count_ones()).checked()?);
                let mut previous = None;
                for token in actual {
                    let bit = labels.iter().position(|&label| label == token).checked()?;
                    check!(mask & (1_u8 << bit) != 0);
                    check!(previous.is_none_or(|prior| prior < bit));
                    previous = Some(bit);
                }
            }
            check!(row.is_ascii() && row.len() <= 50);
        }
        Ok(())
    }

    /// Returns the one emitted property row for `bits` in an owned test string.
    fn properties_text(bits: u8) -> Message {
        let mut row = Message::new();
        EvidenceLines::new(Some(&mut |entry| row.push_str(entry))).properties(bits);
        row
    }

    /// Checks signed RSSI, every GATT property bit and immediate-back recovery labels.
    ///
    /// # Errors
    ///
    /// Return the first mismatch or failed fixture operation with its source location.
    #[test]
    fn rssi_and_characteristic_flags_are_photo_readable() -> Result<(), Message> {
        let state = probe();
        check!(lines(&state).iter().any(|entry| entry.contains("RSSI: -50 dBm")));
        check_eq!(properties_text(0).as_str(), "None");
        for (bits, name) in [
            (1, "Bcast"),
            (2, "R"),
            (4, "WriteCmd"),
            (8, "W"),
            (16, "Notify"),
            (32, "Indicate"),
            (64, "Signed"),
            (128, "Ext"),
        ] {
            check_eq!(properties_text(bits).as_str(), name);
        }
        check_eq!(
            properties_text(255).as_str(),
            "Bcast R WriteCmd W Notify Indicate Signed Ext"
        );
        for error in [
            ProbeError::Connect,
            ProbeError::Timeout,
            ProbeError::Discovery,
            ProbeError::Scan,
        ] {
            check!(error_copy(error).contains('Y'));
            check!(!error_copy(error).contains("hold"));
        }
        Ok(())
    }
    /// Returns every live evidence row for `state` at time zero in owned test strings.
    fn lines(state: &Probe) -> Vec<Message> {
        let mut lines = Vec::new();
        details(
            state,
            0,
            &mut EvidenceLines::new(Some(&mut |entry| lines.push(entry.into()))),
        );
        lines
    }

    /// Rejected prefixes retain lengths/unvalidated handles, and current errors outrank latched headers.
    ///
    /// # Errors
    ///
    /// Return the first mismatch or failed fixture operation with its source location.
    #[test]
    fn rejected_wire_evidence_is_bounded_explicit_and_paginated() -> Result<(), Message> {
        let mut absent = EvidenceLines::new(None);
        rejected_details(None, &mut absent);
        check_eq!(absent.count, 0);
        for length in [0, 1, 2, 3, 5, 19, 20, 42, 253, 0xFFFF] {
            let raw = self::alloc::vec![0xAB; length];
            let rejected = RejectedDeclaration::from_wire(0xFFFF, &raw);
            let mut rows = Vec::<Message>::new();
            rejected_details(
                Some(&rejected),
                &mut EvidenceLines::new(Some(&mut |entry| rows.push(entry.into()))),
            );
            check_eq!(
                rows.first().checked()?.as_str(),
                format!("Rejected decl FFFF / {length} bytes")
            );
            check_eq!(
                rows.get(1).checked()?.as_str(),
                if length >= 3 {
                    "Rejected value field: ABAB (unvalidated)"
                } else {
                    "Rejected value field: missing"
                }
            );
            check_eq!(rows.len(), 3 + length.min(19).div_ceil(16));
            check_eq!(
                rows.get(2).checked()?.as_str(),
                if length > 19 {
                    "Rejected RAW HEX prefix (first 19 bytes)"
                } else {
                    "Rejected RAW HEX (wire order)"
                }
            );
            if length >= 19 {
                check_eq!(
                    rows.get(3).checked()?.as_str(),
                    "AB AB AB AB AB AB AB AB AB AB AB AB AB AB AB AB"
                );
                check_eq!(rows.get(4).checked()?.as_str(), "AB AB AB");
            }
            check!(rows.iter().all(|entry| entry.is_ascii() && entry.len() * 6 <= 300));
            let mut counted = EvidenceLines::new(None);
            rejected_details(Some(&rejected), &mut counted);
            check_eq!(counted.count, rows.len());
        }
        let mut state = Probe::new();
        state.state_mut().fault_latch = FaultLatch::single(Fault::Scan);
        check_eq!(status_copy(&state), "Slow red: scan errors");
        state.state_mut().error = ProbeError::Discovery;
        check_eq!(status_copy(&state), "Discovery: failed; Y back");
        state.state_mut().error = ProbeError::None;
        state.state_mut().fault_latch = FaultLatch::single(Fault::Probe);
        check_eq!(status_copy(&state), "Red: probe error");
        state.state_mut().fault_latch = FaultLatch::EMPTY;
        state.state_mut().malformed_reports = u32::MAX;
        check_eq!(status_copy(&state), "Error:None");
        Ok(())
    }
    /// Clicks the only peer in a fresh `probe` at boot time, before any radio acknowledgment.
    ///
    /// # Errors
    ///
    /// Return a mismatch if the click fails to request inspection of the advertised public address at revision two
    /// or if the details screen does not open while scanning stops.
    fn begin_inspection(probe: &mut Probe) -> Result<(), Message> {
        let expected = Request {
            revision: 2,
            action: Action::Inspect(Peer {
                address: [0; 6],
                random: false,
            }),
        };
        check_eq!(probe.input(Input::Click, 0), Some(expected));
        check_eq!(probe.state().request, expected);
        check_eq!(probe.state().screen, Screen::Details);
        check_eq!(probe.state().phase, RadioPhase::Stopping);
        Ok(())
    }

    /// Returns one public-address peer with flags, negative TX power, manufacturer and standard-service AD fields.
    fn probe() -> Probe {
        let mut state = Probe::new();
        state.state_mut().catalog.observe(Advertisement::new(
            Peer {
                address: [0; 6],
                random: false,
            },
            ReportKind::Connectable,
            -50,
            &[2, 1, 6, 2, 0x0A, 0xF6, 3, 0xFF, 0x34, 0x12, 3, 3, 0x0A, 0x18],
            0,
        ));
        state
    }
    /// Every fault remains visible, legacy absence stays unknown, and first-recorded scan cannot hide a later fault.
    ///
    /// # Errors
    ///
    /// Return the first mismatch or failed fixture operation with its source location.
    #[test]
    fn fault_ledger_keeps_every_source_visible_and_legacy_unknown() -> Result<(), Message> {
        let mut state = probe();
        state.state_mut().fault_latch = FaultLatch::from_parts(0x1FF, 7).checked()?;
        state.state_mut().radio_bus_hz = Some(2_500_000);
        let rows = lines(&state);
        check_eq!(status_copy(&state), "Red: timing");
        check!(
            rows.iter()
                .any(|entry| entry == "First recorded: display completion timeline")
        );
        for fault in Fault::ALL {
            check!(rows.iter().any(|entry| entry == &format!("Latched: {}", fault.label())));
        }
        check!(rows.iter().all(|entry| entry.len() * 6 <= 300));
        check_eq!(page_count(&state), rows.len().div_ceil(LINES));
        let mut legacy = Vec::<Message>::new();
        fault_details(
            None,
            &mut EvidenceLines::new(Some(&mut |entry| legacy.push(entry.into()))),
        );
        check_eq!(legacy.get(1).checked()?.as_str(), "Not recorded by this legacy capture");
        // A scan recorded first must not hide a later steady-red cause.
        state.state_mut().fault_latch =
            FaultLatch::from_parts(Fault::Scan.bit() | Fault::Encoder.bit(), 2).checked()?;
        check_eq!(status_copy(&state), "Red: encoder I2C");
        state.state_mut().catalog = Catalog::new();
        check_eq!(control_hints(&state, 0)[1], "X: Fault details  Y: Pause scan");
        let refreshed = lines(&state);
        check!(refreshed.iter().any(|entry| entry == "Latched: encoder I2C"));
        check!(refreshed.iter().any(|entry| entry == "No selected device"));
        Ok(())
    }

    /// Cached-name provenance and retained reset observations remain bounded without claiming causation.
    ///
    /// # Errors
    ///
    /// Return the first mismatch or failed fixture operation with its source location.
    #[test]
    fn name_and_reset_evidence_are_visible_bounded_and_honest() -> Result<(), Message> {
        use crate::health::restarts::{BootEvidence, RecoveryCause, ResetRecord, ResetStage};
        let mut state = probe();
        let peer = state.selected_device().checked()?.peer;
        state
            .state_mut()
            .catalog
            .observe(Advertisement::new(peer, ReportKind::Connectable, -50, b"\x03\x09TV", 1));
        state
            .state_mut()
            .catalog
            .observe(Advertisement::new(peer, ReportKind::Connectable, -50, &[2, 1, 6], 2));
        state.state_mut().boot = Some(BootEvidence {
            raw_reason: 1,
            boot_type: Some(0),
            previous: Some(ResetRecord {
                stage: ResetStage::Failure(RecoveryCause::RadioStartup),
                elapsed_ms: u32::MAX,
            }),
        });
        let rows = lines(&state);
        check!(rows.iter().any(|entry| entry == "Name source: advertisement / cached"));
        check!(rows.iter().any(|entry| entry == "Previous stage: radio startup"));
        check!(rows.iter().any(|entry| entry.contains("not proven reset cause")));
        check!(rows.iter().all(|entry| entry.is_ascii() && entry.len() * 6 <= 300));
        state.state_mut().boot = None;
        let refreshed = lines(&state);
        check!(!refreshed.iter().any(|entry| entry == "Previous stage: radio startup"));
        Ok(())
    }

    /// Checks signed and little-endian AD decoding beside the unchanged wire-order hexadecimal payload.
    ///
    /// # Errors
    ///
    /// Return the first mismatch or failed fixture operation with its source location.
    #[test]
    fn parsed_fields_and_raw_wire_bytes_are_preserved() -> Result<(), Message> {
        let state = probe();
        let rendered = lines(&state);
        check!(rendered.iter().any(|entry| entry == "Flags: 0x06"));
        check!(rendered.iter().any(|entry| entry == "TX power: -10 dBm"));
        check!(rendered.iter().any(|entry| entry == "Manufacturer ID: 0x1234"));
        check!(rendered.iter().any(|entry| entry == "180A"));
        check!(rendered.iter().any(|entry| entry == "Device Information"));
        check!(
            rendered
                .iter()
                .any(|entry| entry == "02 01 06 02 0A F6 03 FF 34 12 03 03 0A 18")
        );
        Ok(())
    }
    /// Advertisement-only viewing makes no GATT completion claim; explicit inspection displays actual phases.
    ///
    /// # Errors
    ///
    /// Return the first mismatch or failed fixture operation with its source location.
    #[test]
    fn advertisement_view_does_not_claim_a_failed_or_empty_gatt_inspection() -> Result<(), Message> {
        let mut state = probe();
        check_eq!(state.input(Input::Details, 0).checked()?.action, Action::Scan(false));
        let rendered = lines(&state);
        check!(rendered.iter().any(|entry| entry.contains("GATT not inspected")));
        check!(
            !rendered
                .iter()
                .any(|entry| entry.contains("Partial") || entry.contains("0 primary services"))
        );
        check!(rendered.iter().any(|entry| entry.contains("no connection")));

        state.event(Event::State {
            revision: state.state().request.revision,
            phase: RadioPhase::Paused,
            error: ProbeError::None,
        });
        check!(matches!(
            state.input(Input::Click, 1).checked()?.action,
            Action::Inspect(_)
        ));
        for (phase, expected) in [
            (RadioPhase::Stopping, "Waiting for scan / connection cleanup"),
            (RadioPhase::Connecting, "Connecting to selected peer"),
            (RadioPhase::Discovering, "GATT inspection in progress"),
            (RadioPhase::Paused, "Partial / not completed"),
        ] {
            state.event(Event::State {
                revision: state.state().request.revision,
                phase,
                error: ProbeError::Timeout,
            });
            let updated = lines(&state);
            check!(
                updated.iter().any(|entry| entry == expected),
                "wrong status for {phase:?}: {updated:?}"
            );
            check!(!updated.iter().any(|entry| entry.contains("GATT not inspected")));
        }
        Ok(())
    }
    /// Cross-checks footer Inspect offers against actual input admission across screens, phases and freshness edges.
    ///
    /// # Errors
    ///
    /// Return the first mismatch or failed fixture operation with its source location.
    #[test]
    fn footer_only_offers_inspection_when_the_input_path_accepts_it_and_fits_its_rows() -> Result<(), Message> {
        for screen in [Screen::List, Screen::Details] {
            for phase in [
                RadioPhase::Starting,
                RadioPhase::Scanning,
                RadioPhase::Paused,
                RadioPhase::Stopping,
                RadioPhase::Connecting,
                RadioPhase::Discovering,
                RadioPhase::Disconnecting,
                RadioPhase::Fault,
            ] {
                for now in [0, 30_000, 30_001] {
                    let mut state = probe();
                    state.state_mut().screen = screen;
                    state.state_mut().phase = phase;
                    let hints = control_hints(&state, now);
                    let accepts_inspect = state.input(Input::Click, now).is_some();
                    check_eq!(
                        hints[0].contains("Click"),
                        accepts_inspect,
                        "{screen:?}/{phase:?}/{now}"
                    );
                    check!(hints.iter().all(|entry| entry.is_ascii() && entry.len() * 6 <= 304));
                    check!(hints[1].contains("Y:"));
                }
            }
        }
        let empty = Probe::new();
        check!(!control_hints(&empty, 0)[0].contains("Click"));
        check!(!control_hints(&empty, 0)[1].contains("X:"));
        Ok(())
    }
    /// Omitted or rejected records prevent the otherwise completed inspection from claiming enumeration ended.
    ///
    /// # Errors
    ///
    /// Return the first mismatch or failed fixture operation with its source location.
    #[test]
    fn incomplete_or_malformed_inspection_never_claims_enumeration_ended() -> Result<(), Message> {
        let mut state = probe();
        begin_inspection(&mut state)?;
        state.state_mut().phase = RadioPhase::Paused;
        state.state_mut().inspection.complete = true;
        check!(lines(&state).iter().any(|entry| entry == "Enumeration ended"));
        for (omitted, malformed) in [(1, 0), (0, 1)] {
            state.state_mut().inspection.omitted = omitted;
            state.state_mut().inspection.malformed = malformed;
            let rendered = lines(&state);
            check!(!rendered.iter().any(|entry| entry == "Enumeration ended"));
            check!(rendered.iter().any(|entry| entry == "Partial / not completed"));
        }
        Ok(())
    }
    /// A full 64-byte read retains four raw rows while every evidence row stays within 50 characters.
    ///
    /// # Errors
    ///
    /// Return the first mismatch or failed fixture operation with its source location.
    #[test]
    fn all_detail_lines_fit_without_losing_value_bytes() -> Result<(), Message> {
        let mut state = probe();
        begin_inspection(&mut state)?;
        state
            .state_mut()
            .inspection
            .values
            .push(InfoValue {
                service_start: 1,
                handle: 3,
                failure: None,
                elapsed_ms: 1,
                uuid: 0x2A29,
                value: Payload::new(&[0xFE; 64]),
                result: ReadResult::Ok,
            })
            .checked()?;
        let rendered = lines(&state);
        check!(rendered.iter().all(|entry| entry.len() <= 50));
        check_eq!(rendered.iter().filter(|entry| entry.starts_with("FE FE")).count(), 4);
        Ok(())
    }

    /// Exercises failure-stage/reason combinations, maximum fields and all byte codes without row truncation.
    ///
    /// # Errors
    ///
    /// Return the first mismatch or failed fixture operation with its source location.
    #[test]
    fn every_failure_label_and_maximum_evidence_field_is_visible_and_fits() -> Result<(), Message> {
        let mut state = probe();
        begin_inspection(&mut state)?;
        for stage in [
            FailureStage::Connect,
            FailureStage::Mtu,
            FailureStage::Services,
            FailureStage::Characteristics,
            FailureStage::DeviceInfo,
            FailureStage::ConnectionEvents,
            FailureStage::ClientTask,
            FailureStage::Inspection,
        ] {
            for reason in [
                FailureReason::Controller,
                FailureReason::Timeout,
                FailureReason::Disconnected,
                FailureReason::DisconnectCode(255),
                FailureReason::Capacity,
                FailureReason::Att(255),
                FailureReason::Hci(255),
                FailureReason::HciDecode,
                FailureReason::UnexpectedResponse,
                FailureReason::InvalidValue,
                FailureReason::Codec,
                FailureReason::InvalidState,
                FailureReason::NotFound,
                FailureReason::Unsupported,
                FailureReason::Busy,
                FailureReason::Other,
                FailureReason::DeclarationLength,
                FailureReason::DeclarationOrder,
                FailureReason::ValueHandle,
                FailureReason::PeerMismatch,
            ] {
                state.state_mut().failure = Some(InspectionFailure {
                    stage,
                    reason,
                    range: Some((1, 0xFFFF)),
                    last_accepted: Some((0xFFFE, 0xFFFF)),
                    rejected: None,
                    elapsed_ms: Some(u32::MAX),
                });
                let rendered = lines(&state);
                check_eq!(
                    rendered.first().checked()?.as_str(),
                    format!("GATT FAILURE / {}", stage.label())
                );
                check!(
                    rendered
                        .get(1)
                        .checked()?
                        .as_str()
                        .ends_with(if reason.code().is_some() {
                            "0xFF"
                        } else {
                            reason.label()
                        })
                );
                check_eq!(rendered.get(2).checked()?.as_str(), "Stage elapsed: 4294967295 ms");
                check_eq!(rendered.get(3).checked()?.as_str(), "Query range 0001-FFFF");
                check_eq!(
                    rendered.get(4).checked()?.as_str(),
                    "Last accepted decl FFFE / value FFFF"
                );
                check!(rendered.iter().all(|entry| entry.is_ascii() && entry.len() * 6 <= 300));
            }
        }
        state.state_mut().failure = Some(InspectionFailure::new(
            FailureStage::ClientTask,
            FailureReason::Disconnected,
        ));
        let rendered = lines(&state);
        check!(rendered.iter().all(|entry| {
            !entry.contains("Stage elapsed") && !entry.contains("Query range") && !entry.contains("Last accepted")
        }));
        for code in 0..=u8::MAX {
            state.state_mut().failure_context = ConnectionFailureContext {
                local_error: Some(FailureReason::Att(code)),
                disconnect_reason: Some(code),
            };
            let updated = lines(&state);
            check!(
                updated
                    .iter()
                    .any(|entry| entry == &format!("Host ingress: ATT error 0x{code:02X}"))
            );
            check!(
                updated
                    .iter()
                    .any(|entry| entry == &format!("HCI disconnect: 0x{code:02X}"))
            );
            check!(updated.iter().all(|entry| entry.len() * 6 <= 300));
        }
        Ok(())
    }

    /// Maximum global scan counters remain complete and are explicitly not attributed to a peer.
    ///
    /// # Errors
    ///
    /// Return the first mismatch or failed fixture operation with its source location.
    #[test]
    fn scan_evidence_keeps_maximum_counts_and_does_not_blame_a_peer() -> Result<(), Message> {
        let mut state = Probe::new();
        state.state_mut().scan_diagnostics = ScanDiagnostics {
            total: u32::MAX,
            invalid_size: u32::MAX,
            invalid_value: u32::MAX,
            last: Some(ScanFailure {
                kind: ScanErrorKind::InvalidValue,
                revision: u32::MAX,
                index: 254,
                total_reports: 255,
                report_bytes: u16::MAX,
                remaining_bytes: u16::MAX,
                declared_data_len: Some(u8::MAX),
                at_ms: 1,
            }),
        };
        check_eq!(
            state.input(Input::Details, 2),
            Some(Request {
                revision: 2,
                action: Action::Scan(false),
            })
        );
        check_eq!(state.state().screen, Screen::Details);
        state.state_mut().phase = RadioPhase::Paused;
        let hints = control_hints(&state, 2);
        check!(hints[0].contains("pages") && !hints[0].contains("Click"));
        let mut updated = Vec::<Message>::new();
        details(
            &state,
            u64::MAX,
            &mut EvidenceLines::new(Some(&mut |entry| updated.push(entry.into()))),
        );
        check!(
            updated
                .iter()
                .any(|entry| entry == "Not attributed to the selected device")
        );
        check!(
            updated
                .iter()
                .any(|entry| entry == "Bad batches 4294967295 / size 4294967295")
        );
        check!(updated.iter().any(|entry| entry == "Invalid value 4294967295"));
        check!(
            updated
                .iter()
                .any(|entry| entry == "Scan revision 4294967295 / entry 255/255")
        );
        check!(
            updated
                .iter()
                .any(|entry| entry == "Last InvalidValue / 18446744073709551s ago")
        );
        check!(
            updated
                .iter()
                .any(|entry| entry == "Report bytes 65535 / remaining 65535")
        );
        check!(updated.iter().any(|entry| entry == "Declared data length: 255"));
        check!(updated.iter().all(|entry| entry.is_ascii() && entry.len() * 6 <= 300));
        let pages = page_count(&state);
        check_eq!(pages, updated.len().div_ceil(10));
        check_eq!(
            state.input(Input::Back, 2),
            Some(Request {
                revision: 3,
                action: Action::Scan(true),
            })
        );
        check_eq!(state.state().screen, Screen::List);
        check!(control_hints(&state, 2)[1].contains("X: Scan diagnostics"));
        state
            .state_mut()
            .scan_diagnostics
            .last
            .as_mut()
            .checked()?
            .declared_data_len = None;
        check!(
            lines(&state)
                .iter()
                .any(|entry| entry == "Declared data length: missing header byte")
        );
        Ok(())
    }

    /// Batch-level scan failures describe boundaries without inventing a record or a missing header byte.
    ///
    /// # Errors
    ///
    /// Return the first mismatch or failed fixture operation with its source location.
    #[test]
    fn scan_batch_failures_have_explicit_live_and_saved_boundary_labels() -> Result<(), Message> {
        for (count, index, remaining, kind, expected) in [
            (0, 0, 0, ScanErrorKind::InvalidValue, "Invalid batch report count: 0"),
            (26, 0, 10, ScanErrorKind::InvalidValue, "Invalid batch report count: 26"),
            (
                1,
                1,
                1,
                ScanErrorKind::InvalidSize,
                "Trailing bytes after 1 declared reports",
            ),
        ] {
            let scan = ScanDiagnostics {
                total: 1,
                invalid_size: u32::from(kind == ScanErrorKind::InvalidSize),
                invalid_value: u32::from(kind == ScanErrorKind::InvalidValue),
                last: Some(ScanFailure {
                    kind,
                    revision: 7,
                    index,
                    total_reports: count,
                    report_bytes: 10 + remaining,
                    remaining_bytes: remaining,
                    declared_data_len: None,
                    at_ms: 1,
                }),
            };
            for now in [Some(2), None] {
                let mut rows = Vec::<Message>::new();
                scan_details(
                    &scan,
                    now,
                    &mut EvidenceLines::new(Some(&mut |line| rows.push(line.into()))),
                );
                check!(rows.iter().any(|line| line == expected), "{rows:?}");
                check!(
                    rows.iter()
                        .all(|line| !line.contains("entry") && !line.contains("missing header"))
                );
                check!(rows.iter().any(|line| line == "Data length: not a record failure"));
                check!(rows.iter().all(|line| line.len() * 6 <= 300));
            }
        }
        Ok(())
    }

    /// Future observations report unavailable age while equal/later snapshots show zero/elapsed seconds.
    ///
    /// # Errors
    ///
    /// Return the first mismatch or failed fixture operation with its source location.
    #[test]
    fn scan_observation_newer_than_ui_snapshot_has_unavailable_age() -> Result<(), Message> {
        let mut state = Probe::new();
        state.state_mut().scan_diagnostics.record(ScanFailure {
            kind: ScanErrorKind::InvalidSize,
            revision: 1,
            index: 0,
            total_reports: 1,
            report_bytes: 3,
            remaining_bytes: 3,
            declared_data_len: None,
            at_ms: 5,
        });
        for (now, expected) in [
            (4, "Last InvalidSize / age unavailable"),
            (5, "Last InvalidSize / 0s ago"),
            (1005, "Last InvalidSize / 1s ago"),
        ] {
            let mut rows = Vec::<Message>::new();
            details(
                &state,
                now,
                &mut EvidenceLines::new(Some(&mut |line| rows.push(line.into()))),
            );
            check!(rows.iter().any(|line| line == expected), "{rows:?}");
            check!(rows.iter().all(|line| line.len() * 6 <= 300));
        }
        Ok(())
    }

    /// All HCI reasons preserve cleanup acknowledgment independently of whether termination was normal.
    ///
    /// # Errors
    ///
    /// Return the first mismatch or failed fixture operation with its source location.
    #[test]
    fn shared_live_and_saved_link_lines_separate_cleanup_ack_from_abnormal_termination() -> Result<(), Message> {
        let link = Some(LinkInfo {
            connected_at_ms: 2,
            connect_elapsed_ms: 1,
            interval_us: 30_000,
            latency: 0,
            supervision_timeout_us: 4_000_000,
            att_mtu: Some(23),
        });
        for reason in (0..=u8::MAX).map(Some).chain([None]) {
            let mut rows = Vec::<Message>::new();
            link_details(
                link,
                [true; 4],
                true,
                reason,
                &mut EvidenceLines::new(Some(&mut |entry| rows.push(entry.into()))),
            );
            check!(rows.iter().any(|entry| entry == "Disconnect cleanup: acknowledged"));
            check_eq!(
                rows.iter()
                    .any(|entry| entry == "Termination not clean / inspect reason"),
                !matches!(reason, Some(0x13 | 0x16))
            );
            check!(rows.iter().all(|entry| entry.is_ascii() && entry.len() * 6 <= 300));
            if reason == Some(0x22) {
                check!(rows.iter().any(|entry| entry == "Disconnect reason: 0x22"));
                check!(rows.iter().any(|entry| entry == "LL response timeout"));
            }
        }
        Ok(())
    }
}
