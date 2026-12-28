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
//! Synthetic documentation pixels, not vehicle readings or recommended limits.
//! From the repository root:
//! `cargo run --manifest-path host/Cargo.toml --example widget_gallery -- target/widget-gallery`
//! Convert the emitted PPMs losslessly to PNG; keep their native dimensions.
use core::error::Error;
use std::fs::{self, File};
use std::path::Path;
use std::{env, io};

use dashboard_config::{
    Channel,
    Color,
    GaugeKind,
    Geometry,
    IgnitionWarningPresentation,
    MAX_FILE_BYTES,
    Orientation,
    PixelRect,
    Placement,
    Readout,
    Secondary,
    Span,
    ValidatedConfig,
    default_config,
    default_ignition_widget,
    default_widget,
    encode,
    validate,
};
use dashboard_host_validation::acquisition::{AcquisitionModel, DashboardSnapshot};
use dashboard_host_validation::configured_scene::Layout;
use dashboard_host_validation::dashboard::{DashboardScene, Overlay};
use dashboard_host_validation::display::St7789Renderer;
use dashboard_host_validation::presentation::PresentationState;
use dashboard_host_validation::render::FpsMode;
use dashboard_host_validation::vehicle_status::VehicleStatus;
use dashboard_host_validation::view_state::{WarningPage, WarningPager};
use dashboard_host_validation::{AlignedFrame, colors};
use io::{BufWriter, Write};

/// Final canonical sensor-order values: bar, five Celsius channels, volts and lambda.
const VALUES: [f32; 8] = [1.20, 95., 90., 80., 30., 700., 13.8, 1.00];
/// Synthetic sawtooth amplitudes in the same canonical units as VALUES.
const AMPLITUDES: [f32; 8] = [0.30, 6., 5., 5., 4., 50., 0.4, 0.04];
/// Final boot-relative observation time in milliseconds; its sawtooth phase is zero.
const NOW_MS: u64 = 118_000;

/// Emits scalar/gauge and grouped ignition fixtures to the sole CLI directory, with full/cropped PPMs, configs and
/// coverage TSV.
///
/// # Errors
/// Returns argument, rendering, encoding or I/O errors, possibly after replacing earlier outputs.
fn main() -> Result<(), Box<dyn Error>> {
    let mut args = env::args_os().skip(1);
    let destination = args.next().ok_or("expected output directory")?;
    if args.next().is_some() {
        return Err("expected only one output directory".into());
    }
    let directory = Path::new(&destination);
    fs::create_dir_all(directory.join("full"))?;
    fs::create_dir_all(directory.join("configs"))?;
    let mut manifest = BufWriter::new(File::create(directory.join("coverage.tsv"))?);
    writeln!(
        manifest,
        "stem\tchannel\tstyle\tspan\tx\ty\twidth\theight\tcanonical_value"
    )?;
    for (channel, name) in Channel::ALL.into_iter().zip([
        "boost",
        "oil",
        "coolant",
        "dsg",
        "iat",
        "egt",
        "ecu-voltage",
        "lambda-afr",
    ]) {
        render(
            directory,
            &mut manifest,
            &format!("widget-{name}"),
            channel,
            GaugeKind::Numeric,
            Span::TwoByOne,
        )?;
    }
    for (kind, name) in
        GaugeKind::ALL
            .into_iter()
            .zip(["numeric", "circular", "needle", "horizontal", "vertical", "segmented"])
    {
        for (span, size) in [
            (Span::OneByOne, "1x1"),
            (Span::TwoByOne, "2x1"),
            (Span::TwoByTwo, "2x2"),
        ] {
            render(
                directory,
                &mut manifest,
                &format!("gauge-{name}-{size}"),
                Channel::Boost,
                kind,
                span,
            )?;
        }
    }
    for (orientation, shape) in [
        (Orientation::Landscape, "landscape"),
        (Orientation::Portrait, "portrait"),
    ] {
        for (mode, name) in [
            (Readout::IgnitionNumeric, "numeric"),
            (Readout::IgnitionStatus, "status"),
            (Readout::IgnitionStatusAndNumber, "combined"),
        ] {
            for (span, size) in [
                (Span::OneByOne, "1x1"),
                (Span::TwoByOne, "2x1"),
                (Span::TwoByTwo, "2x2"),
            ] {
                render_ignition(
                    directory,
                    &mut manifest,
                    &format!("ignition-{name}-{shape}-{size}"),
                    orientation,
                    span,
                    mode,
                    None,
                )?;
            }
        }
        for (presentation, name) in [
            (IgnitionWarningPresentation::Global, "global"),
            (IgnitionWarningPresentation::CylinderLines, "cylinders"),
        ] {
            render_ignition(
                directory,
                &mut manifest,
                &format!("ignition-warning-{name}-{shape}"),
                orientation,
                Span::TwoByTwo,
                Readout::IgnitionStatusAndNumber,
                Some(presentation),
            )?;
        }
    }
    manifest.flush()?;
    Ok(())
}

/// Writes `stem` config/full/cropped images under `directory` and appends one row to `manifest` for
/// `channel`/`kind`/`span`. Uses synthetic history every 50 ms with warnings disabled.
///
/// # Errors
/// Returns invalid fixture, encoding or write errors after any earlier writes.
fn render(
    directory: &Path,
    manifest: &mut impl Write,
    stem: &str,
    channel: Channel,
    kind: GaugeKind,
    span: Span,
) -> Result<(), Box<dyn Error>> {
    let mut raw = default_config();
    raw.views.first_mut().ok_or("missing first view")?.name = "SYNTHETIC"
        .try_into()
        .map_err(|error| format!("invalid name: {error:?}"))?;
    raw.widgets.clear();
    let mut widget = default_widget(
        channel,
        1,
        1,
        Placement {
            column: 0,
            row: 0,
            span,
        },
    );
    widget.warning.enabled = false;
    widget.gauge.kind = kind;
    widget.display.graph = true;
    widget.display.average = true;
    widget.display.extrema = true;
    widget.display.trend = true.into();
    if channel == Channel::Boost {
        widget.advanced.readout = Readout::Bar;
        widget.advanced.secondary = Secondary::Psi;
    }
    let rect = widget.placement.rect().ok_or("invalid widget area")?;
    raw.widgets
        .push(widget)
        .map_err(|rejected| format!("widget capacity exceeded: {rejected:?}"))?;
    let config = validate(raw).map_err(|error| format!("fixture admission: {error:?}"))?;
    let mut model = AcquisitionModel::demo_configured(&config);
    // Fifty-millisecond synthetic observations preserve actual freshness/history semantics.
    // The final sawtooth phase is zero, so the visible sample is exactly VALUES.
    for (time, step) in (0..=NOW_MS).step_by(50).zip((0_u8..80).cycle()) {
        let phase = (f32::from(step) - 40.) / 40.;
        let mut values = VALUES;
        for (value, amplitude) in values.iter_mut().zip(AMPLITUDES) {
            let offset = amplitude * phase;
            *value += offset;
        }
        if !model.ingest_batch(values, time) {
            return Err(format!("rejected sample at {time} ms").into());
        }
    }
    let snapshot = model.snapshot();
    write_case(directory, stem, &config, &snapshot, None)?;
    let source = match channel {
        Channel::Boost => "Boost",
        Channel::Oil => "Oil",
        Channel::Water => "Water",
        Channel::Dsg => "Dsg",
        Channel::Iat => "Iat",
        Channel::Egt => "Egt",
        Channel::Battery => "Battery",
        Channel::Lambda => "Lambda",
    };
    let gauge = match kind {
        GaugeKind::Numeric => "Numeric",
        GaugeKind::Circular => "Circular",
        GaugeKind::Dial => "Dial",
        GaugeKind::Horizontal => "Horizontal",
        GaugeKind::Vertical => "Vertical",
        GaugeKind::Segmented => "Segmented",
    };
    let size = span_label(span);
    writeln!(
        manifest,
        "{stem}\t{source}\t{gauge}\t{size}\t{}\t{}\t{}\t{}\t{}",
        rect.x,
        rect.y,
        rect.width,
        rect.height,
        VALUES.get(channel.index()).ok_or("unknown channel index")?
    )?;
    Ok(())
}

/// Writes one synthetic group `mode`/`span`/`orientation` case to `directory`,
/// records `stem` in `manifest`, and optionally enables a `warning` popup layout.
///
/// Uses fresh signed degrees `[0,-2.5,0,-1.25]`.
///
/// # Errors
/// Returns fixture, warning, encoding or output errors after any earlier writes.
fn render_ignition(
    directory: &Path,
    manifest: &mut impl Write,
    stem: &str,
    orientation: Orientation,
    span: Span,
    mode: Readout,
    warning: Option<IgnitionWarningPresentation>,
) -> Result<(), Box<dyn Error>> {
    let mut raw = default_config();
    raw.orientation = orientation;
    raw.views.first_mut().ok_or("missing first view")?.name = "SYNTHETIC"
        .try_into()
        .map_err(|error| format!("invalid name: {error:?}"))?;
    raw.widgets.clear();
    let mut widget = default_ignition_widget(
        1,
        1,
        Placement {
            column: 0,
            row: 0,
            span,
        },
    );
    widget.advanced.readout = mode;
    widget.warning.enabled = warning.is_some();
    widget.advanced.ignition_warning = warning.unwrap_or(IgnitionWarningPresentation::Global);
    let rect = widget
        .placement
        .rect_in(orientation.geometry())
        .ok_or("invalid oriented widget area")?;
    raw.widgets
        .push(widget)
        .map_err(|rejected| format!("widget capacity exceeded: {rejected:?}"))?;
    let config = validate(raw).map_err(|error| format!("fixture admission: {error:?}"))?;
    let mut model = AcquisitionModel::demo_configured(&config);
    for at in (NOW_MS - 2000..=NOW_MS).step_by(50) {
        if !model.ingest_ignition_demo([0.0, -2.5, 0.0, -1.25], at) {
            return Err(format!("rejected ignition sample at {at} ms").into());
        }
    }
    let snapshot = model.snapshot();
    let popup = warning
        .map(|_| {
            WarningPager::new()
                .select(&config, &snapshot, 1, NOW_MS, true)
                .ok_or("missing fresh warning after dwell")
        })
        .transpose()?;
    write_case(directory, stem, &config, &snapshot, popup)?;
    let style = match mode {
        Readout::IgnitionNumeric => "IgnitionNumeric",
        Readout::IgnitionStatus => "IgnitionStatus",
        Readout::IgnitionStatusAndNumber => "IgnitionStatusAndNumber",
        Readout::Celsius
        | Readout::Fahrenheit
        | Readout::FollowBoost
        | Readout::Bar
        | Readout::Psi
        | Readout::Kpa
        | Readout::Volts
        | Readout::Lambda
        | Readout::Afr
        | Readout::LambdaAndAfr => return Err("unsupported ignition readout".into()),
    };
    let popup_label = match warning {
        Some(IgnitionWarningPresentation::Global) => "Some(Global)",
        Some(IgnitionWarningPresentation::CylinderLines) => "Some(CylinderLines)",
        None => "None",
    };
    let size = span_label(span);
    writeln!(
        manifest,
        "{stem}\tIgnitionRetard\t{style}/{popup_label}\t{size}\t{}\t{}\t{}\t{}\t0,-2.5,0,-1.25",
        rect.x, rect.y, rect.width, rect.height
    )?;
    Ok(())
}

/// Encodes admitted `config` and draws `snapshot` at `NOW_MS` under `stem` in
/// `directory`, with optional qualified `popup`. Writes full/native first-widget
/// crops and the binary configuration.
///
/// # Errors
/// Returns missing widget, invalid rectangle, encoding or I/O errors after any prior writes.
fn write_case(
    directory: &Path,
    stem: &str,
    config: &ValidatedConfig,
    snapshot: &DashboardSnapshot,
    popup: Option<WarningPage>,
) -> Result<(), Box<dyn Error>> {
    let geometry = config.config().orientation.geometry();
    let rect = config
        .config()
        .widgets
        .first()
        .ok_or("missing first widget")?
        .placement
        .rect_in(geometry)
        .ok_or("missing widget area")?;
    let mut encoded = vec![0; MAX_FILE_BYTES];
    fs::write(
        directory.join("configs").join(format!("{stem}.eav")),
        encode(config, &mut encoded).map_err(|error| format!("fixture encoding: {error:?}"))?,
    )?;
    let mut presentation = PresentationState::new();
    let readings = presentation.prepare(config, snapshot, 1, NOW_MS, false);
    let scene = DashboardScene {
        readings: Some(&readings),
        layout: Layout::new(config, 1, false),
        measurements: snapshot,
        now_ms: NOW_MS,
        status: VehicleStatus::Demo,
        blink_on: false,
        boost_psi: false,
        fps_mode: FpsMode::Off,
        fps_instant: 0.,
        fps_average: 0.,
        backgrounds: [colors::BLACK; 8],
        overlay: popup.map(Overlay::warnings),
    };
    let mut frame = AlignedFrame::boxed();
    scene.draw_full(&mut St7789Renderer::with_geometry(&mut frame.0, geometry));
    ppm(
        &directory.join("full").join(format!("{stem}.ppm")),
        &frame,
        PixelRect {
            x: 0,
            y: 0,
            width: geometry.width(),
            height: geometry.height(),
        },
        geometry,
    )?;
    ppm(&directory.join(format!("{stem}.ppm")), &frame, rect, geometry)?;
    Ok(())
}

/// Writes `rect` from `frame` with its native `geometry` stride as RGB888 P6 to
/// `path`. Invalid/empty rectangles fail before opening the file.
///
/// # Errors
/// Returns invalid input, create, write or flush errors, possibly after partial replacement.
fn ppm(
    path: &Path,
    frame: &AlignedFrame,
    rect: PixelRect,
    geometry: Geometry,
) -> io::Result<()> {
    let valid = rect.width != 0
        && rect.height != 0
        && rect
            .x
            .checked_add(rect.width)
            .is_some_and(|end| end <= geometry.width())
        && rect
            .y
            .checked_add(rect.height)
            .is_some_and(|end| end <= geometry.height());
    if !valid {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "rectangle outside native framebuffer",
        ));
    }
    let mut output = BufWriter::new(File::create(path)?);
    write!(output, "P6\n{} {}\n255\n", rect.width, rect.height)?;
    let stride = usize::from(geometry.width())
        .checked_mul(2)
        .ok_or(io::ErrorKind::InvalidInput)?;
    for row in frame
        .0
        .chunks_exact(stride)
        .skip(usize::from(rect.y))
        .take(usize::from(rect.height))
    {
        for pixel in row
            .as_chunks::<2>()
            .0
            .iter()
            .skip(usize::from(rect.x))
            .take(usize::from(rect.width))
        {
            output.write_all(&Color(u16::from_be_bytes(*pixel)).rgb888())?;
        }
    }
    output.flush()
}

/// Return the stable manifest label for the cell dimensions of `span`.
const fn span_label(span: Span) -> &'static str {
    match span {
        Span::OneByOne => "OneByOne",
        Span::TwoByOne => "TwoByOne",
        Span::TwoByTwo => "TwoByTwo",
    }
}
