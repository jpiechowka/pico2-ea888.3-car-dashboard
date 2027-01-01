//! Bounded diagnostic drawing shared by firmware and synthetic previews.
//! Callers capture measurements before drawing; this module owns no producer.
//!
//! # Examples
//!
//! ```
//! use dashboard_config::ControlMap;
//! use dashboard_core::debug_view::{DebugData, DebugPage};
//! use dashboard_core::display::{FrameBuffer, St7789Renderer};
//! let map = ControlMap::default();
//! let data = DebugData::default();
//! let page = DebugPage::new(&data, &map);
//! let mut frame = FrameBuffer::new();
//!
//! page.draw(&mut St7789Renderer::new(&mut frame));
//! assert!(
//!     frame.iter().any(|byte| *byte != 0),
//!     "unavailable measurements still draw labels"
//! );
//! ```
use core::convert::Infallible;
use core::fmt::{self, Write};

use dashboard_config::{ControlMap, ControlPage, Geometry};
use embedded_graphics::mono_font::MonoTextStyle;
use embedded_graphics::mono_font::ascii::FONT_4X6;
use embedded_graphics::pixelcolor::Rgb565;
use embedded_graphics::prelude::*;
use embedded_graphics::primitives::Rectangle;
use embedded_graphics::text::Text;
use heapless::String;
use num_traits::ToPrimitive as _;

use crate::backlight::Brightness;
use crate::configured_scene::target_geometry;
use crate::controls::navigation_hint;
use crate::diagnostic_values::{rate_text, work_text};
use crate::display::timing::FrameTrace;
use crate::ui::{BLACK, GREEN, LABEL_FONT, WHITE, YELLOW};

/// None is unavailable, not a measured zero. CPU frequencies are exact Hz
/// from configuration/register-derived metadata, not physical measurements.
///
/// # Examples
///
/// ```
/// use dashboard_core::debug_view::DebugData;
/// let data = DebugData {
///     frame_count: Some(0),
///     ..DebugData::default()
/// };
/// assert_eq!(data.frame_count, Some(0), "observed zero completions");
/// assert_eq!(data.current_fps, None, "no completed rate interval");
/// ```
#[derive(Clone, Copy, Debug, Default)]
pub struct DebugData<'page> {
    /// Captured reset classification label, not a proven root cause.
    pub reset_cause: Option<&'page str>,
    /// Already derived acquisition/adapter status label.
    pub source_status: Option<&'page str>,
    /// Configuration fallback/fault flag; absent shows unknown, false clears the row.
    pub config_fault: Option<bool>,
    /// Optional specific label used only when `config_fault` is true.
    pub config_fault_label: Option<&'page str>,
    /// Latest completed-transfer rate per second; invalid/negative values display unavailable.
    pub current_fps: Option<f32>,
    /// Window-average completed-transfer rate per second; not physical scanout FPS.
    pub average_fps: Option<f32>,
    /// Completed software frame count from the adapter's instrumentation.
    pub frame_count: Option<u32>,
    /// Coherent completed frame timing/cycle/source-age observation.
    pub trace: Option<FrameTrace>,
    /// Current requested brightness state, separate from measured panel luminance.
    pub brightness: Option<Brightness>,
    /// Captured persistence state label, such as saved/default/pending.
    pub settings_status: Option<&'page str>,
    /// Instrumented render/flush ownership swaps.
    pub buffer_swaps: Option<u32>,
    /// Instrumented waits for an in-flight transfer, not necessarily faults.
    pub buffer_waits: Option<u32>,
    /// Current render slot 0 or 1; other values display unavailable.
    pub render_buffer_idx: Option<usize>,
    /// Current flush slot 0 or 1; other values display unavailable.
    pub flush_buffer_idx: Option<usize>,
    /// Core 0 current stack-pointer usage sample in KiB, not continuous high-water.
    pub core0_stack_used_kb: Option<u32>,
    /// Core 0 configured stack capacity in KiB; displayed only in `1..=512`.
    pub core0_stack_total_kb: Option<u32>,
    /// Core 1 retained observed stack-pointer usage in KiB, not continuous high-water.
    pub core1_stack_used_kb: Option<u32>,
    /// Core 1 configured stack capacity in KiB; displayed only in `1..=512`.
    pub core1_stack_total_kb: Option<u32>,
    /// Linked/static RAM accounting in KiB, not dynamic allocation high-water.
    pub static_ram_kb: Option<u32>,
    /// RAM capacity in KiB; invalid/zero/>512 capacity becomes unavailable.
    pub ram_total_kb: Option<u32>,
    /// Tenths of percent, retaining the existing firmware producer units.
    pub cpu0_util_percent: Option<u32>,
    /// Instrumented acquisition work in tenths of percent `0..=1000`, not whole-core utilization.
    pub cpu1_util_percent: Option<u32>,
    /// Observed frame-work cycles, displayed as truncated decimal thousands.
    pub frame_cycles: Option<u32>,
    /// Requested CPU clock in Hz, displayed after the configured value.
    pub requested_cpu_hz: Option<u32>,
    /// Configuration/register-derived CPU clock in Hz, preserving all fractional MHz digits.
    pub configured_cpu_hz: Option<u32>,
    /// Requested SPI clock in Hz, displayed rounded to tenths of MHz.
    pub requested_spi_hz: Option<u32>,
    /// Divider-derived SPI clock in Hz; missing divider evidence remains unavailable.
    pub configured_spi_hz: Option<u32>,
    /// Requested core regulator voltage in millivolts.
    pub requested_voltage_mv: Option<u32>,
    /// Register-derived regulator setting in millivolts, not a measured voltage.
    pub vreg_setting_mv: Option<u32>,
    /// Caller-reported number of allocated framebuffers.
    pub framebuffer_count: Option<u32>,
    /// Bytes per framebuffer, displayed as truncated KiB.
    pub framebuffer_bytes: Option<u32>,
}

/// One synchronous row operation. Firmware yields after each member of ALL.
///
/// # Examples
///
/// ```
/// use dashboard_core::debug_view::DebugLine;
/// assert_eq!(
///     DebugLine::ALL.first(),
///     Some(&DebugLine::TimingHeader),
///     "first software row"
/// );
/// assert_eq!(
///     DebugLine::ALL.last(),
///     Some(&DebugLine::ControlsHint),
///     "last navigation row"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DebugLine {
    /// Software timing section heading.
    TimingHeader,
    /// Current completed-transfer FPS.
    DoneFps,
    /// Averaged completed-transfer FPS.
    AverageFps,
    /// Completed frame count.
    CompletedFrames,
    /// Completed trace's render interval in microseconds.
    RenderTime,
    /// Observed flush interval through HAL return in microseconds.
    TransferTime,
    /// Trace's end-to-end frame interval in microseconds.
    FrameTime,
    /// Sample age at completion, truncated to milliseconds when available.
    SampleAge,
    /// Buffer ownership section heading.
    BuffersHeader,
    /// Instrumented buffer swaps.
    Swaps,
    /// Pipeline wait count without treating ordinary backpressure as failure.
    Waits,
    /// Current render slot 0 or 1 or unavailable.
    RenderBuffer,
    /// Current flush slot 0 or 1 or unavailable.
    FlushBuffer,
    /// UI core section heading.
    Core0Header,
    /// Instrumented UI work percentage, not whole-core utilization.
    Core0Utilization,
    /// Observed frame CPU cycles in decimal thousands.
    FrameCycles,
    /// Current core 0 stack-pointer sample/capacity in KiB.
    Core0Stack,
    /// Acquisition core section heading.
    Core1Header,
    /// Instrumented acquisition work percentage.
    Core1Utilization,
    /// Retained core 1 stack-pointer sample/capacity in KiB.
    Core1Stack,
    /// Configuration and memory section heading.
    SystemHeader,
    /// Configured/requested CPU MHz with exact fractional digits.
    CpuClock,
    /// Register-setting/requested regulator millivolts.
    VregSetting,
    /// Divider-derived/requested SPI MHz rounded to tenths.
    SpiClock,
    /// Static RAM accounting/capacity in KiB.
    Ram,
    /// Framebuffer count and per-buffer KiB.
    Framebuffers,
    /// Brightness and preference persistence status.
    BrightnessSettings,
    /// Captured reset classification label.
    ResetCause,
    /// Captured source status label.
    SourceStatus,
    /// Configuration fault/fallback label or blank when healthy admission is known.
    ConfigFault,
    /// Explicit HAL-return versus physical-scanout qualification.
    TransferNote,
    /// Current Debug-to-Logs navigation route and protected recovery hint.
    ControlsHint,
}

impl DebugLine {
    /// Fixed 32-operation order; portrait lays these vertically and firmware can yield between operations.
    pub const ALL: [Self; 32] = [
        Self::TimingHeader,
        Self::DoneFps,
        Self::AverageFps,
        Self::CompletedFrames,
        Self::RenderTime,
        Self::TransferTime,
        Self::FrameTime,
        Self::SampleAge,
        Self::BuffersHeader,
        Self::Swaps,
        Self::Waits,
        Self::RenderBuffer,
        Self::FlushBuffer,
        Self::Core0Header,
        Self::Core0Utilization,
        Self::FrameCycles,
        Self::Core0Stack,
        Self::Core1Header,
        Self::Core1Utilization,
        Self::Core1Stack,
        Self::SystemHeader,
        Self::CpuClock,
        Self::VregSetting,
        Self::SpiClock,
        Self::Ram,
        Self::Framebuffers,
        Self::BrightnessSettings,
        Self::ResetCause,
        Self::SourceStatus,
        Self::ConfigFault,
        Self::TransferNote,
        Self::ControlsHint,
    ];

    /// Returns landscape x/baseline-y/row-width pixels, with two full-width footer rows.
    ///
    /// The timing title occupies the first left row. See
    /// [`complete_measured_screen_matches_independent_literal_bitmap`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/debug_view.rs).
    const fn position(self) -> (i32, i32, u32) {
        let (left, baseline): (i32, i32) = match self {
            Self::TimingHeader => (4, 12),
            Self::DoneFps => (4, 26),
            Self::AverageFps => (4, 40),
            Self::CompletedFrames => (4, 54),
            Self::RenderTime => (4, 68),
            Self::TransferTime => (4, 82),
            Self::FrameTime => (4, 96),
            Self::SampleAge => (4, 110),
            Self::BuffersHeader => (4, 128),
            Self::Swaps => (4, 142),
            Self::Waits => (4, 156),
            Self::RenderBuffer => (4, 170),
            Self::FlushBuffer => (4, 184),
            Self::Core0Header => (164, 12),
            Self::Core0Utilization => (164, 26),
            Self::FrameCycles => (164, 40),
            Self::Core0Stack => (164, 54),
            Self::Core1Header => (164, 72),
            Self::Core1Utilization => (164, 86),
            Self::Core1Stack => (164, 100),
            Self::SystemHeader => (164, 118),
            Self::CpuClock => (164, 132),
            Self::VregSetting => (164, 146),
            Self::SpiClock => (164, 160),
            Self::Ram => (164, 174),
            Self::Framebuffers => (164, 188),
            Self::BrightnessSettings => (164, 202),
            Self::ResetCause => (4, 198),
            Self::SourceStatus => (4, 212),
            Self::ConfigFault => (164, 212),
            Self::TransferNote => (4, 226),
            Self::ControlsHint => (4, 236),
        };
        (
            left,
            baseline,
            if matches!(self, Self::TransferNote | Self::ControlsHint) {
                316
            } else {
                156
            },
        )
    }
}

/// Borrowed immutable capture and controls for synchronous/resumable diagnostic drawing.
///
/// # Examples
///
/// ```
/// use dashboard_config::ControlMap;
/// use dashboard_core::debug_view::{DebugData, DebugLine, DebugPage};
/// use dashboard_core::display::{FrameBuffer, St7789Renderer};
/// let map = ControlMap::default();
/// let data = DebugData::default();
/// let page = DebugPage::new(&data, &map);
/// let mut frame = FrameBuffer::new();
///
/// for line in DebugLine::ALL {
///     page.draw_line(&mut St7789Renderer::new(&mut frame), line);
/// }
/// assert!(
///     frame.as_chunks::<2>().0.contains(&[0xFF_u8, 0xE0]),
///     "yellow rate label"
/// );
/// ```
#[derive(Debug)]
pub struct DebugPage<'page> {
    /// Already captured values; rendering acquires no producer/measurement locks.
    data: &'page DebugData<'page>,
    /// Accepted controls used to derive navigation hints at draw time.
    map: &'page ControlMap,
}

impl<'page> DebugPage<'page> {
    /// Returns a page borrowing captured `data` and accepted control `map`; neither is copied or mutated.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::ControlMap;
    /// use dashboard_core::debug_view::{DebugData, DebugLine, DebugPage};
    /// use dashboard_core::display::{FrameBuffer, St7789Renderer};
    /// let map = ControlMap::default();
    /// let data = DebugData::default();
    /// let page = DebugPage::new(&data, &map);
    /// let mut frame = FrameBuffer::new();
    ///
    /// page.draw_line(&mut St7789Renderer::new(&mut frame), DebugLine::DoneFps);
    /// assert!(
    ///     frame.iter().any(|byte| *byte != 0),
    ///     "missing rate has a visible label"
    /// );
    /// assert!(
    ///     data.current_fps.is_none(),
    ///     "drawing never manufactures measurements"
    /// );
    /// ```
    #[inline]
    #[must_use = "draw the captured page or one of its rows"]
    pub const fn new(
        data: &'page DebugData<'page>,
        map: &'page ControlMap,
    ) -> Self {
        Self { data, map }
    }

    /// Host/browser convenience. Firmware uses `draw_fresh_row` and cooperative yields.
    /// Clears native geometry on `display` then draws all 32 rows.
    /// No measurement acquisition or physical transfer occurs here.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::ControlMap;
    /// use dashboard_core::debug_view::{DebugData, DebugPage};
    /// use dashboard_core::display::{FrameBuffer, St7789Renderer};
    /// let map = ControlMap::default();
    /// let data = DebugData::default();
    /// let page = DebugPage::new(&data, &map);
    /// let mut frame = FrameBuffer::new();
    ///
    /// page.draw(&mut St7789Renderer::new(&mut frame));
    /// assert!(
    ///     frame.iter().any(|byte| *byte != 0),
    ///     "unavailable measurements still draw labels"
    /// );
    /// ```
    #[inline]
    pub fn draw<D>(
        &self,
        display: &mut D,
    ) where
        D: DrawTarget<Color = Rgb565, Error = Infallible>,
    {
        let geometry = target_geometry(display);
        let Ok(()) = display
            .clipped(&Rectangle::new(
                Point::zero(),
                Size::new(u32::from(geometry.width()), u32::from(geometry.height())),
            ))
            .clear(BLACK);
        for index in 0..DebugLine::ALL.len() {
            self.draw_fresh_row(display, index);
        }
    }

    /// Draws zero-based `index` in [`DebugLine::ALL`] on a freshly cleared black `display`.
    /// Rows are disjoint, and the target borrow ends before the next firmware yield.
    /// Invalid indices do nothing. Use [`Self::draw_line`] to replace an existing row.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::ControlMap;
    /// use dashboard_core::debug_view::{DebugData, DebugLine, DebugPage};
    /// use dashboard_core::display::{FrameBuffer, St7789Renderer};
    /// let map = ControlMap::default();
    /// let data = DebugData::default();
    /// let page = DebugPage::new(&data, &map);
    /// let mut frame = FrameBuffer::new();
    /// for index in 0..DebugLine::ALL.len() {
    ///     page.draw_fresh_row(&mut St7789Renderer::new(&mut frame), index);
    /// }
    /// assert!(
    ///     frame.as_chunks::<2>().0.contains(&[7, 224]),
    ///     "green headings"
    /// );
    /// ```
    #[inline]
    pub fn draw_fresh_row<D>(
        &self,
        display: &mut D,
        index: usize,
    ) where
        D: DrawTarget<Color = Rgb565, Error = Infallible>,
    {
        if let Some(&line) = DebugLine::ALL.get(index) {
            self.paint_line(display, line, Some(index));
        }
    }

    /// Clears and draws one `line` on `display`, clipping to its reserved row.
    /// Exact 240x320 uses compact portrait rows; other geometry uses landscape lanes.
    /// Invalid work/rate/buffer/memory observations remain unavailable; long labels
    /// are bounded UTF-8 prefixes with controls replaced by `?`. Raster writes are infallible.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::ControlMap;
    /// use dashboard_core::debug_view::{DebugData, DebugLine, DebugPage};
    /// use dashboard_core::display::{FrameBuffer, St7789Renderer};
    /// let map = ControlMap::default();
    /// let data = DebugData::default();
    /// let page = DebugPage::new(&data, &map);
    /// let mut frame = FrameBuffer::new();
    ///
    /// page.draw_line(
    ///     &mut St7789Renderer::new(&mut frame),
    ///     DebugLine::TimingHeader,
    /// );
    /// assert!(
    ///     frame.as_chunks::<2>().0.contains(&[0x07_u8, 0xE0]),
    ///     "green title"
    /// );
    /// assert!(
    ///     frame.iter().skip(10_240).all(|byte| *byte == 0),
    ///     "untouched rows"
    /// );
    /// ```
    #[inline]
    pub fn draw_line<D>(
        &self,
        display: &mut D,
        line: DebugLine,
    ) where
        D: DrawTarget<Color = Rgb565, Error = Infallible>,
    {
        self.paint_line(display, line, None);
    }

    /// Formats and paints the captured `line` into its clipped row on `display`.
    /// `fresh_index` is the known order on an empty page. Absence requests a
    /// standalone replacement, which must erase stale ink before drawing.
    fn paint_line<D>(
        &self,
        display: &mut D,
        line: DebugLine,
        fresh_index: Option<usize>,
    ) where
        D: DrawTarget<Color = Rgb565, Error = Infallible>,
    {
        let portrait = target_geometry(display) == Geometry::Portrait;
        let (left, baseline, width) = if portrait {
            let Some(index) = fresh_index
                .or_else(|| DebugLine::ALL.iter().position(|&candidate| candidate == line))
                .and_then(|ordinal| i32::try_from(ordinal).ok())
            else {
                return;
            };
            (4_i32, 9_i32.strict_add(index.strict_mul(9)), 232)
        } else {
            line.position()
        };
        let Ok(glyphs) = usize::try_from(width.strict_div(if portrait { 4 } else { 6 })) else {
            return;
        };
        let mut text = LineText::new(glyphs);
        self.format_line(line, &mut text);
        draw_row(
            display,
            (left, baseline, width),
            &text.value,
            self.color(line),
            portrait,
            fresh_index.is_none(),
        );
    }

    /// Return the RGB565 ink for `line`. Both work rows turn yellow only at
    /// valid observations above 85 percent, leaving unknown rates white.
    ///
    /// The timing title remains green even with zero completions. See
    /// [`complete_measured_screen_matches_independent_literal_bitmap`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/debug_view.rs).
    fn color(
        &self,
        line: DebugLine,
    ) -> Rgb565 {
        match line {
            DebugLine::TimingHeader
            | DebugLine::BuffersHeader
            | DebugLine::Core0Header
            | DebugLine::Core1Header
            | DebugLine::SystemHeader
            | DebugLine::TransferNote
            | DebugLine::ControlsHint => GREEN,
            DebugLine::DoneFps
            | DebugLine::AverageFps
            | DebugLine::FrameTime
            | DebugLine::SourceStatus
            | DebugLine::ConfigFault => YELLOW,
            DebugLine::Core0Utilization
                if self
                    .data
                    .cpu0_util_percent
                    .is_some_and(|work| (851..=1000).contains(&work)) =>
            {
                YELLOW
            }
            DebugLine::Core1Utilization
                if self
                    .data
                    .cpu1_util_percent
                    .is_some_and(|work| (851..=1000).contains(&work)) =>
            {
                YELLOW
            }
            DebugLine::CompletedFrames
            | DebugLine::RenderTime
            | DebugLine::TransferTime
            | DebugLine::SampleAge
            | DebugLine::Swaps
            | DebugLine::Waits
            | DebugLine::RenderBuffer
            | DebugLine::FlushBuffer
            | DebugLine::Core0Utilization
            | DebugLine::FrameCycles
            | DebugLine::Core0Stack
            | DebugLine::Core1Utilization
            | DebugLine::Core1Stack
            | DebugLine::CpuClock
            | DebugLine::VregSetting
            | DebugLine::SpiClock
            | DebugLine::Ram
            | DebugLine::Framebuffers
            | DebugLine::BrightnessSettings
            | DebugLine::ResetCause => WHITE,
        }
    }

    /// Format `line` from this capture into the initially empty `text`.
    /// Timing and work are software observations only. Missing data stays distinct from zero.
    ///
    /// A measured zero frame count prints a zero. See
    /// [`complete_measured_screen_matches_independent_literal_bitmap`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/debug_view.rs).
    fn format_line(
        &self,
        line: DebugLine,
        text: &mut LineText,
    ) {
        let data = self.data;
        match line {
            DebugLine::TimingHeader => text.append(format_args!("SOFTWARE TIMING")),
            DebugLine::DoneFps => fps(text, "Done FPS", data.current_fps),
            DebugLine::AverageFps => fps(text, "Avg. FPS", data.average_fps),
            DebugLine::CompletedFrames => {
                text.append(format_args!("Frame: {}", Available(data.frame_count)));
            }
            DebugLine::RenderTime => duration(text, "Render", data.trace.map(|trace| trace.render_us()), "us"),
            DebugLine::TransferTime => {
                duration(
                    text,
                    "Flush*",
                    data.trace.map(|trace| trace.transfer_observed_us()),
                    "us",
                );
            }
            DebugLine::FrameTime => duration(text, "Frame", data.trace.map(|trace| trace.total_us()), "us"),
            DebugLine::SampleAge => {
                duration(
                    text,
                    "Age*",
                    data.trace
                        .and_then(|trace| trace.sample_age_us())
                        .map(|value| value.strict_div(1000)),
                    "ms",
                );
            }
            DebugLine::BuffersHeader => text.append(format_args!("BUFFERS")),
            DebugLine::Swaps => {
                text.append(format_args!("Swaps: {}", Available(data.buffer_swaps)));
            }
            DebugLine::Waits => {
                text.append(format_args!("Waits: {}", Available(data.buffer_waits)));
            }
            DebugLine::RenderBuffer => buffer(text, "Render: ", data.render_buffer_idx),
            DebugLine::FlushBuffer => buffer(text, "Flush:  ", data.flush_buffer_idx),
            DebugLine::Core0Header => text.append(format_args!("CORE 0")),
            DebugLine::Core0Utilization => util(text, "UI work", data.cpu0_util_percent),
            DebugLine::FrameCycles => {
                text.append(format_args!(
                    "Cycles: {}K",
                    Available(data.frame_cycles.map(|value| value.strict_div(1000)))
                ));
            }
            DebugLine::Core0Stack => memory(text, "SP now", data.core0_stack_used_kb, data.core0_stack_total_kb),
            DebugLine::Core1Header => text.append(format_args!("CORE 1")),
            DebugLine::Core1Utilization => util(text, "Acq work", data.cpu1_util_percent),
            DebugLine::Core1Stack => memory(text, "SP seen", data.core1_stack_used_kb, data.core1_stack_total_kb),
            DebugLine::SystemHeader => text.append(format_args!("SYSTEM")),
            DebugLine::CpuClock => {
                pair(
                    text,
                    "CPU",
                    data.configured_cpu_hz.map(Mhz),
                    data.requested_cpu_hz.map(Mhz),
                    "M",
                );
            }
            DebugLine::VregSetting => pair(text, "Vset", data.vreg_setting_mv, data.requested_voltage_mv, "mV"),
            DebugLine::SpiClock => {
                pair(
                    text,
                    "SPI",
                    data.configured_spi_hz.map(SpiMhz),
                    data.requested_spi_hz.map(SpiMhz),
                    "M",
                );
            }
            DebugLine::Ram => memory(text, "Static", data.static_ram_kb, data.ram_total_kb),
            DebugLine::Framebuffers => {
                text.append(format_args!(
                    "FB: {}x{}K",
                    Available(data.framebuffer_count),
                    Available(data.framebuffer_bytes.map(|bytes| bytes.strict_div(1024)))
                ));
            }
            DebugLine::BrightnessSettings => text.brightness(data.brightness, data.settings_status),
            DebugLine::ResetCause => {
                text.append(format_args!("Reset: {}", data.reset_cause.unwrap_or("--")));
            }
            DebugLine::SourceStatus => {
                text.append(format_args!("{}", data.source_status.unwrap_or("SOURCE:--")));
            }
            DebugLine::ConfigFault => text.config(data.config_fault, data.config_fault_label),
            DebugLine::TransferNote => text.append(format_args!("*HAL return, not scanout")),
            DebugLine::ControlsHint => {
                text.append(format_args!(
                    "{}",
                    navigation_hint(self.map, ControlPage::Debug, ControlPage::Logs).as_str(),
                ));
            }
        }
    }
}

/// Also used for the separate Logs hint row; coordinates remain absolute.
///
/// Draws `text` in `color` on `display` at `position` (left, baseline, width in pixels).
/// `portrait` selects a seven-pixel compact row instead of ten. `erase` replaces
/// old ink with black first. The caller supplies sanitized text and representable
/// panel coordinates. Writes stay clipped to the reserved row and are infallible.
///
/// Long lines stay inside the admitted landscape column. See
/// [`every_operation_clips_maximum_values_to_row_column_panel_and_actual_target`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/debug_view.rs).
pub(crate) fn draw_row<D>(
    display: &mut D,
    position: (i32, i32, u32),
    text: &str,
    color: Rgb565,
    portrait: bool,
    erase: bool,
) where
    D: DrawTarget<Color = Rgb565, Error = Infallible>,
{
    let (left, baseline, width) = position;
    let (ascent, height, font) = if portrait {
        (5_i32, 7, &FONT_4X6)
    } else {
        (7_i32, 10, LABEL_FONT)
    };
    let bounds = Rectangle::new(Point::new(left, baseline.strict_sub(ascent)), Size::new(width, height));
    let mut row = display.clipped(&bounds);
    if erase {
        let Ok(()) = row.clear(BLACK);
    }
    let Ok(_) = Text::new(text, Point::new(left, baseline), MonoTextStyle::new(font, color)).draw(&mut row);
}

/// Formats a bounded sanitized prefix without scanning the rest of a long label.
struct LineText {
    /// Retained valid UTF-8 prefix, at most 64 bytes.
    value: String<64>,
    /// Remaining Unicode scalar/glyph budget; byte capacity can stop writing earlier.
    remaining: usize,
}
impl LineText {
    /// Append the captured `brightness` and settings `status`. Each absent
    /// field has a separate unavailable marker.
    ///
    /// Full brightness and the saved status share one row. See
    /// [`complete_measured_screen_matches_independent_literal_bitmap`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/debug_view.rs).
    fn brightness(
        &mut self,
        brightness: Option<Brightness>,
        status: Option<&str>,
    ) {
        if let Some(level) = brightness {
            self.append(format_args!("{}", level.label()));
        } else {
            self.append(format_args!("BL: --"));
        }
        self.append(format_args!(" {}", status.unwrap_or("--")));
    }

    /// Append the configured `label` only when `fault` is known and present.
    /// A known good configuration leaves this row blank.
    ///
    /// A known healthy configuration clears the earlier fault. See
    /// [`per_line_replay_clears_fault_and_sanitizes_bounded_utf8_labels`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/debug_view.rs).
    fn config(
        &mut self,
        fault: Option<bool>,
        label: Option<&str>,
    ) {
        self.append(format_args!(
            "{}",
            match fault {
                Some(true) => label.unwrap_or("CONFIG!"),
                Some(false) => "",
                None => "CONFIG:--",
            }
        ));
    }

    /// Append `arguments` to this sanitized line. A formatter failure blanks
    /// the row and prevents a following suffix from masquerading as a value.
    ///
    /// An incomplete degree sign stops later suffixes. See
    /// [`bounded_prefix_preserves_whole_scalars`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/debug_view.rs).
    fn append(
        &mut self,
        arguments: fmt::Arguments<'_>,
    ) {
        if self.write_fmt(arguments).is_err() {
            self.value.clear();
            self.remaining = 0;
        }
    }

    /// Returns an empty bounded formatter allowing at most `glyphs` Unicode scalars and 64 bytes.
    ///
    /// A four-glyph line admits the complete degree sign. See
    /// [`bounded_prefix_preserves_whole_scalars`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/debug_view.rs).
    const fn new(glyphs: usize) -> Self {
        Self {
            value: String::new(),
            remaining: glyphs,
        }
    }
}
impl Write for LineText {
    /// Appends a bounded prefix of `s`, replacing controls with `?` and stopping
    /// at glyph/UTF-8-byte capacity. Returns success even when clipped; does not scan
    /// the suffix beyond the remaining glyph budget.
    ///
    /// A newline uses one question-mark glyph. See
    /// [`bounded_prefix_preserves_whole_scalars`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/debug_view.rs).
    fn write_str(
        &mut self,
        s: &str,
    ) -> fmt::Result {
        for glyph in s.chars().take(self.remaining) {
            let character = if glyph.is_control() { '?' } else { glyph };
            if self.value.push(character).is_err() {
                self.remaining = 0;
                break;
            }
            self.remaining = self.remaining.strict_sub(1);
        }
        Ok(())
    }
}

/// Display wrapper preserving absence as `--`, independent of valid numeric zero.
struct Available<T>(
    /// Optional already admitted observation to format.
    Option<T>,
);
impl<T: fmt::Display> fmt::Display for Available<T> {
    /// Writes the present value or `--` to `f`; returns the formatter's result.
    ///
    /// Absent stack measurements stay distinct from zero. See
    /// [`unavailable_work_and_stack_observations_are_not_rendered_as_zero`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/debug_view.rs).
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        match self.0.as_ref() {
            Some(value) => value.fmt(f),
            None => f.write_str("--"),
        }
    }
}

/// Integer arithmetic retains every meaningful fractional MHz digit.
struct Mhz(
    /// Exact integer Hz, rendered as decimal MHz without insignificant trailing zeros.
    u32,
);
impl fmt::Display for Mhz {
    /// Writes exact decimal MHz to `f`; returns its write result without floating-point rounding.
    ///
    /// The CPU row retains meaningful fractional digits. See
    /// [`exact_hz_preserves_fractional_and_sub100mhz_clocks_without_overflow`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/debug_view.rs).
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        write!(f, "{}", self.0.strict_div(1_000_000))?;
        let mut fraction = self.0.strict_rem(1_000_000);
        if fraction != 0 {
            let mut digits = 6_usize;
            while fraction.is_multiple_of(10) {
                fraction = fraction.strict_div(10);
                digits = digits.strict_sub(1);
            }
            write!(f, ".{fraction:0digits$}")?;
        }
        Ok(())
    }
}
/// Compact SPI display wrapper intentionally rounded to one decimal MHz.
struct SpiMhz(
    /// Configured/requested integer Hz, converted to f32 only for compact display.
    u32,
);
impl fmt::Display for SpiMhz {
    /// Writes rounded tenths of MHz to `f`; returns its formatting result.
    ///
    /// A 72.6 MHz SPI clock retains its tenth. See
    /// [`complete_measured_screen_matches_independent_literal_bitmap`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/debug_view.rs).
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        write!(f, "{:.1}", self.0.to_f32().ok_or(fmt::Error)? / 1_000_000.0)
    }
}
/// Appends `label` and optional transfers/second `value` to `text`, using shared
/// invalid/negative-rate admission and bounded destination clipping.
///
/// Negative rates show no measured value. See
/// [`negative_fps_is_unavailable_instead_of_a_negative_transfer_rate`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/debug_view.rs).
fn fps(
    text: &mut LineText,
    label: &str,
    value: Option<f32>,
) {
    text.append(format_args!("{label}: {}", rate_text(value)));
}
/// Appends `label`, optional nonnegative `value` and caller unit suffix `unit`
/// to `text`; missing observations show `--` without a fabricated duration.
///
/// A zero render interval retains its unit. See
/// [`complete_measured_screen_matches_independent_literal_bitmap`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/debug_view.rs).
fn duration(
    text: &mut LineText,
    label: &str,
    value: Option<u64>,
    unit: &str,
) {
    match value {
        Some(amount) => text.append(format_args!("{label}: {amount} {unit}")),
        None => text.append(format_args!("{label}: --")),
    }
}
/// Appends `label` and slot `value` to `text`, rendering only indices 0 and 1 as buffers and all others as unavailable.
///
/// Buffer indices over one lose the buffer label. See
/// [`impossible_memory_and_buffer_observations_remain_unavailable`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/debug_view.rs).
fn buffer(
    text: &mut LineText,
    label: &str,
    value: Option<usize>,
) {
    match value.filter(|&index| index < 2) {
        Some(amount) => text.append(format_args!("{label}buf{amount}")),
        None => text.append(format_args!("{label}--")),
    }
}

/// Returns admitted `(used, total)` KiB observations: `total` must be `1..=512`,
/// and `used` must not exceed it. Invalid capacity suppresses both; valid zero usage remains zero.
///
/// Usage above capacity is unavailable. See
/// [`impossible_memory_and_buffer_observations_remain_unavailable`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/debug_view.rs).
fn memory_pair(
    used: Option<u32>,
    total: Option<u32>,
) -> (Option<u32>, Option<u32>) {
    let capacity = total.filter(|&value| (1..=512).contains(&value));
    (
        used.filter(|&value| capacity.is_some_and(|limit| value <= limit)),
        capacity,
    )
}
/// Appends `label` and instrumented work `value` in tenths of percent to `text`;
/// missing or >1000 observations use the shared unavailable representation.
///
/// Missing work observations remain unavailable. See
/// [`unavailable_work_and_stack_observations_are_not_rendered_as_zero`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/debug_view.rs).
fn util(
    text: &mut LineText,
    label: &str,
    value: Option<u32>,
) {
    text.append(format_args!("{label}: {}", work_text(value)));
}

/// Write `label`, `configured` and `requested` values in that order into `text`
/// with a shared `suffix`. Missing fields are shown independently as `--`.
///
/// Configured 290.4 MHz precedes requested 290 MHz. See
/// [`complete_measured_screen_matches_independent_literal_bitmap`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/debug_view.rs).
fn pair<T>(
    text: &mut LineText,
    label: &str,
    configured: Option<T>,
    requested: Option<T>,
    suffix: &str,
) where
    T: fmt::Display,
{
    text.append(format_args!(
        "{label}:{}/{}{suffix}",
        Available(configured),
        Available(requested)
    ));
}

/// Append `label` and validated `used` and `total` KiB to `text`.
/// A missing or impossible capacity invalidates both numbers.
///
/// Zero used KiB remains visible beside a valid capacity. See
/// [`complete_measured_screen_matches_independent_literal_bitmap`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/debug_view.rs).
fn memory(
    text: &mut LineText,
    label: &str,
    used: Option<u32>,
    total: Option<u32>,
) {
    let (observed, capacity) = memory_pair(used, total);
    text.append(format_args!(
        "{label}: {}K/{}K",
        Available(observed),
        Available(capacity)
    ));
}

#[cfg(test)]
/// Prefix clipping must not splice a later field into truncated evidence.
mod tests {
    use super::LineText;
    /// # Panics
    /// Panics on a split UTF-8 scalar, an unescaped control or a suffix after overflow.
    #[test]
    fn bounded_prefix_preserves_whole_scalars() {
        let mut text = LineText::new(4);
        text.append(format_args!("A\n\u{00b0}C!"));
        assert_eq!(text.value.as_str(), "A?\u{00b0}C", "four sanitized glyphs");
        let mut bytes = LineText::new(58);
        for _ in 0_u8..21 {
            bytes.append(format_args!("\u{20ac}"));
        }
        bytes.append(format_args!("\u{00b0}"));
        bytes.append(format_args!("!"));
        assert_eq!(bytes.value.len(), 63, "no following suffix");
    }
}
