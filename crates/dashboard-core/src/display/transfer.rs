//! ST7789 transaction ordering shared by the device and host fault tests.
use core::fmt;
use core::future::poll_fn;
use core::task::Poll;

use dashboard_config::Orientation;

use super::FrameBuffer;
use super::regions::DamagePlan;

/// Exclusive ST7789 command/payload owner. Implementations retain byte borrows
/// until the underlying transfer is finished.
///
/// This protocol does not support cancellation. Returned errors must obey the CS rules below.
/// Futures borrow the owner until completion and need not be Send. Keep them on the owning executor.
///
/// # Examples
///
/// ```
/// use core::pin::pin;
/// use core::task::{Context, Poll, Waker};
///
/// use dashboard_core::display::transfer::{PanelBus, WireCapture};
/// let mut context = Context::from_waker(Waker::noop());
/// let mut trace = [0; 8];
/// let mut bus = WireCapture::new(&mut trace);
/// assert_eq!(
///     pin!(PanelBus::command(&mut bus, 0x36, &[0x60])).poll(&mut context),
///     Poll::Ready(Ok(())),
///     "address mode"
/// );
/// assert_eq!(bus.bytes(), [0x36, 0x60], "mode before pixels");
/// ```
pub trait PanelBus {
    /// Underlying bus failure, potentially after partial command/pixel effects.
    type Error;
    /// Requires a deselected bus. Sends `command` with DC low and `parameters` with DC high. Returns success
    /// or a transport error; leaves CS high on either normal return.
    ///
    /// # Examples
    ///
    /// ```
    /// use core::pin::pin;
    /// use core::task::{Context, Poll, Waker};
    ///
    /// use dashboard_core::display::transfer::{PanelBus, WireCapture};
    /// let mut context = Context::from_waker(Waker::noop());
    /// let mut trace = [0; 8];
    /// let mut bus = WireCapture::new(&mut trace);
    /// assert_eq!(
    ///     pin!(PanelBus::command(&mut bus, 0x36, &[0x60])).poll(&mut context),
    ///     Poll::Ready(Ok(())),
    ///     "address mode"
    /// );
    /// assert_eq!(bus.bytes(), [0x36, 0x60], "command followed by parameters");
    /// ```
    fn command(
        &mut self,
        command: u8,
        parameters: &[u8],
    ) -> impl Future<Output = Result<(), Self::Error>>;
    /// Requires a deselected bus. Sends RAMWR and returns success with CS low/data mode ready for payloads,
    /// or a transport error with CS high.
    ///
    /// # Examples
    ///
    /// ```
    /// use core::pin::pin;
    /// use core::task::{Context, Poll, Waker};
    ///
    /// use dashboard_core::display::transfer::{PanelBus, WireCapture};
    /// let mut context = Context::from_waker(Waker::noop());
    /// let mut trace = [0; 8];
    /// let mut bus = WireCapture::new(&mut trace);
    /// assert_eq!(
    ///     pin!(PanelBus::begin_pixels(&mut bus)).poll(&mut context),
    ///     Poll::Ready(Ok(())),
    ///     "start RAMWR"
    /// );
    /// assert!(bus.selected(), "CS remains asserted");
    /// PanelBus::end_pixels(&mut bus);
    /// ```
    fn begin_pixels(&mut self) -> impl Future<Output = Result<(), Self::Error>>;
    /// Writes wire-order RGB565 `bytes`, preserving CS. Invokes `on_started`, if
    /// present, after first polling the actual payload future. Returns the bus
    /// result; an error may follow partial pixels. Completion does not imply scanout.
    ///
    /// # Examples
    ///
    /// ```
    /// use core::pin::pin;
    /// use core::task::{Context, Poll, Waker};
    ///
    /// use dashboard_core::display::transfer::{PanelBus, WireCapture};
    /// let mut context = Context::from_waker(Waker::noop());
    /// let mut trace = [0; 8];
    /// let mut bus = WireCapture::new(&mut trace);
    /// assert_eq!(
    ///     pin!(PanelBus::begin_pixels(&mut bus)).poll(&mut context),
    ///     Poll::Ready(Ok(())),
    ///     "start RAMWR"
    /// );
    /// assert_eq!(
    ///     pin!(PanelBus::pixels(&mut bus, &[0xF8, 0], Some(|| {}))).poll(&mut context),
    ///     Poll::Ready(Ok(())),
    ///     "red pixel"
    /// );
    /// PanelBus::end_pixels(&mut bus);
    /// assert_eq!(bus.bytes(), [0x2C, 0xF8, 0], "RGB565 MSB first");
    /// ```
    fn pixels<F>(
        &mut self,
        bytes: &[u8],
        on_started: Option<F>,
    ) -> impl Future<Output = Result<(), Self::Error>>
    where
        F: FnOnce();
    /// Releases CS after every successful begin, including a returned payload
    /// error. The caller must already have awaited the payload before invoking it.
    ///
    /// # Examples
    ///
    /// ```
    /// use core::pin::pin;
    /// use core::task::{Context, Poll, Waker};
    ///
    /// use dashboard_core::display::transfer::{PanelBus, WireCapture};
    /// let mut context = Context::from_waker(Waker::noop());
    /// let mut trace = [0; 8];
    /// let mut bus = WireCapture::new(&mut trace);
    /// assert_eq!(
    ///     pin!(PanelBus::begin_pixels(&mut bus)).poll(&mut context),
    ///     Poll::Ready(Ok(())),
    ///     "start RAMWR"
    /// );
    /// PanelBus::end_pixels(&mut bus);
    /// assert!(!bus.selected(), "release after last payload");
    /// ```
    fn end_pixels(&mut self);
}

/// Bounded offline ST7789 wire replay. Captures commands, parameters and
/// pixels in order without touching hardware or retaining any input borrow.
///
/// This records the MOSI bytes. It does not sample the clock, DC or CS pins.
/// Provide space for all window commands and the desired payload, or deliberately
/// stop at a write boundary to exercise callback and selection cleanup.
///
/// # Examples
///
/// ```
/// use dashboard_core::display::transfer::WireCapture;
/// let mut bytes = [0x55; 42];
/// let capture = WireCapture::new(&mut bytes);
/// assert!(capture.bytes().is_empty(), "previous contents stay private");
/// ```
pub struct WireCapture<'storage> {
    /// Caller-owned output. Only the initialized prefix belongs to this replay.
    bytes: &'storage mut [u8],
    /// Count of completed bytes, including command and address bytes.
    written: usize,
    /// True between a successful RAMWR and end of selection.
    selected: bool,
}

/// Rejected replay operation. Earlier successful writes remain in the capture.
///
/// # Examples
///
/// ```
/// use core::pin::pin;
/// use core::task::{Context, Poll, Waker};
///
/// use dashboard_core::display::transfer::{PanelBus, WireCapture, WireError};
/// let mut context = Context::from_waker(Waker::noop());
/// let mut trace = [0; 0];
/// let mut bus = WireCapture::new(&mut trace);
/// assert_eq!(
///     pin!(PanelBus::begin_pixels(&mut bus)).poll(&mut context),
///     Poll::Ready(Err(WireError::Capacity)),
///     "no room for RAMWR"
/// );
/// ```
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WireError {
    /// The entire attempted write did not fit. No prefix of that write was copied.
    Capacity,
    /// A command was attempted while selected, or a payload outside a selection.
    Sequence,
    /// Empty or incomplete RGB565 pixel.
    Payload,
}

impl<'storage> WireCapture<'storage> {
    /// Return an empty replay borrowing `bytes`. Prior contents remain invisible.
    /// No heap, DMA or GPIO access. A zero-byte capture rejects the first command.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::transfer::WireCapture;
    /// let mut bytes = [0x55; 42];
    /// let capture = WireCapture::new(&mut bytes);
    /// assert!(!capture.selected(), "idle bus");
    /// ```
    #[must_use = "retain the recorder for the plan"]
    #[inline]
    pub const fn new(bytes: &'storage mut [u8]) -> Self {
        Self {
            bytes,
            written: 0,
            selected: false,
        }
    }

    /// Return the complete ordered command/parameter/payload prefix in wire order.
    ///
    /// # Examples
    ///
    /// ```
    /// use core::pin::pin;
    /// use core::task::{Context, Poll, Waker};
    ///
    /// use dashboard_core::display::transfer::{PanelBus, WireCapture};
    /// let mut context = Context::from_waker(Waker::noop());
    /// let mut trace = [0; 8];
    /// let mut bus = WireCapture::new(&mut trace);
    /// assert_eq!(
    ///     pin!(PanelBus::command(&mut bus, 0x36, &[0x60])).poll(&mut context),
    ///     Poll::Ready(Ok(())),
    ///     "address mode"
    /// );
    /// assert_eq!(bus.bytes(), [0x36, 0x60], "only initialized bytes");
    /// ```
    #[must_use = "inspect the ordered wire bytes"]
    #[inline]
    pub fn bytes(&self) -> &[u8] { self.bytes.get(..self.written).unwrap_or_default() }

    /// Return true while the replay expects pixels after a successful RAMWR.
    ///
    /// # Examples
    ///
    /// ```
    /// use core::pin::pin;
    /// use core::task::{Context, Poll, Waker};
    ///
    /// use dashboard_core::display::transfer::{PanelBus, WireCapture};
    /// let mut context = Context::from_waker(Waker::noop());
    /// let mut trace = [0; 8];
    /// let mut bus = WireCapture::new(&mut trace);
    /// assert_eq!(
    ///     pin!(PanelBus::begin_pixels(&mut bus)).poll(&mut context),
    ///     Poll::Ready(Ok(())),
    ///     "start RAMWR"
    /// );
    /// assert!(bus.selected(), "RAMWR holds CS");
    /// bus.end_pixels();
    /// assert!(!bus.selected(), "payload ended");
    /// ```
    #[must_use = "check cleanup before the next operation"]
    #[inline]
    pub const fn selected(&self) -> bool { self.selected }

    /// Append optional command `opcode` and all `data` in one accepted operation.
    /// A two-byte buffer admits RAMWR but rejects a following RGB565 pixel.
    /// See [`wire_capture_retains_only_complete_operations`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/host/tests/panel_transfer.rs).
    ///
    /// # Errors
    /// Return [`WireError::Capacity`] before modifying any byte if space runs out.
    fn append(
        &mut self,
        opcode: Option<u8>,
        data: &[u8],
    ) -> Result<(), WireError> {
        let header = usize::from(opcode.is_some());
        let end = self
            .written
            .checked_add(header)
            .and_then(|offset| offset.checked_add(data.len()))
            .ok_or(WireError::Capacity)?;
        let dest = self.bytes.get_mut(self.written..end).ok_or(WireError::Capacity)?;
        let (prefix, payload) = dest.split_at_mut(header);
        if let Some(command) = opcode {
            prefix.copy_from_slice(&[command]);
        }
        payload.copy_from_slice(data);
        self.written = end;
        Ok(())
    }
}

impl fmt::Debug for WireCapture<'_> {
    /// Show selection and size without logging framebuffer bytes.
    ///
    /// # Errors
    /// Returns formatting failures from `f`.
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("WireCapture")
            .field("written", &self.written)
            .field("selected", &self.selected)
            .finish_non_exhaustive()
    }
}

impl PanelBus for WireCapture<'_> {
    /// Only ordering, payload framing and bounded capture limits can fail offline.
    type Error = WireError;

    /// Return a future recording `command` and `parameters` together on its first poll.
    /// A valid command starts and ends with the bus deselected.
    ///
    /// # Errors
    /// Reject active pixel selection or insufficient capacity without changing the trace.
    #[inline]
    fn command(
        &mut self,
        command: u8,
        parameters: &[u8],
    ) -> impl Future<Output = Result<(), Self::Error>> {
        // Record only when polled. Constructing and dropping a future is inert.
        poll_fn(move |_context| {
            Poll::Ready(if self.selected {
                Err(WireError::Sequence)
            } else {
                self.append(Some(command), parameters)
            })
        })
    }

    /// Start a selected payload, recording the RAMWR opcode on success.
    ///
    /// # Errors
    /// Return the original selection or capacity error, leaving the state unchanged.
    #[inline]
    async fn begin_pixels(&mut self) -> Result<(), Self::Error> {
        self.command(0x2C, &[]).await?;
        self.selected = true;
        Ok(())
    }

    /// Return a future that calls `on_started` on first poll, then accepts the complete RGB565 `bytes`.
    /// The caller still ends selection after a failed payload attempt.
    ///
    /// # Errors
    /// Reject missing selection, empty/odd length or insufficient space without copying.
    #[inline]
    fn pixels<Start>(
        &mut self,
        bytes: &[u8],
        on_started: Option<Start>,
    ) -> impl Future<Output = Result<(), Self::Error>>
    where
        Start: FnOnce(),
    {
        let mut start = on_started;
        poll_fn(move |_context| {
            if let Some(notify) = start.take() {
                notify();
            }
            Poll::Ready(if !self.selected {
                Err(WireError::Sequence)
            } else if bytes.is_empty() || !bytes.len().is_multiple_of(2) {
                Err(WireError::Payload)
            } else {
                self.append(None, bytes)
            })
        })
    }

    /// Mark the replay deselected. No wire byte accompanies this edge.
    #[inline]
    fn end_pixels(&mut self) { self.selected = false; }
}

/// The framebuffer borrow spans every region. Never cancel an active transfer
/// and release its lease. Empty plans emit no commands and no start callback.
///
/// Uses exclusive `bus` to send immutable `frame` bytes selected by `plan`;
/// invokes `on_started` at the first payload's first poll. Returns success or the
/// first bus error, releasing CS after returned payload errors. Cancellation may
/// bypass that cleanup; earlier regions can remain changed on failure.
///
/// # Errors
/// Return the first bus error. Any previously written regions may be visible.
///
/// # Panics
/// Only a broken internal region invariant could put a split past the buffer.
/// The [`super::damage::Region`] constructors bound all addresses.
/// A panicking bus or callback can leave CS asserted, as can cancellation.
///
/// # Examples
///
/// ```
/// use core::pin::pin;
/// use core::task::{Context, Poll, Waker};
///
/// use dashboard_core::display::FrameBuffer;
/// use dashboard_core::display::damage::DamagePlan;
/// use dashboard_core::display::transfer::{WireCapture, WireError, flush_plan};
/// let mut context = Context::from_waker(Waker::noop());
/// let mut bytes = [0; 11];
/// let mut bus = WireCapture::new(&mut bytes);
/// let frame = FrameBuffer::new();
/// let plan = DamagePlan::full();
/// let result = pin!(flush_plan(&mut bus, &frame, &plan, || {})).poll(&mut context);
/// assert_eq!(
///     result,
///     Poll::Ready(Err(WireError::Capacity)),
///     "commands fit, pixels do not"
/// );
/// assert!(!bus.selected(), "returned error released CS");
/// ```
#[inline]
pub async fn flush_plan<Bus, Notify>(
    bus: &mut Bus,
    frame: &FrameBuffer,
    plan: &DamagePlan,
    on_started: Notify,
) -> Result<(), Bus::Error>
where
    Bus: PanelBus,
    Notify: FnOnce(),
{
    let mut start = Some(on_started);
    for region in plan.regions() {
        bus.command(0x2A, region.columns().as_flattened()).await?;
        bus.command(0x2B, region.rows().as_flattened()).await?;
        bus.begin_pixels().await?;
        for range in region.payload_ranges() {
            // The private region constructor and the two fixed strides guarantee
            // that both splits fit. Keep the end check before calculating the
            // borrowed suffix, including at the last pixel of the last row.
            let (through_end, _) = frame.split_at(range.end);
            let (_, payload) = through_end.split_at(range.start);
            if let Err(error) = bus.pixels(payload, start.take()).await {
                bus.end_pixels();
                return Err(error);
            }
        }
        bus.end_pixels();
    }
    Ok(())
}

/// Returns the MADCTL byte for `orientation`; ML/MH/RGB remain zero in this
/// application's existing mapping.
///
/// Bit meanings and native window dimensions:
/// [Pimoroni ST7789 driver](https://github.com/pimoroni/pimoroni-pico/blob/main/drivers/st7789/st7789.cpp).
/// The upstream driver uses a different ML policy for landscape.
///
/// # Examples
///
/// ```
/// use dashboard_config::Orientation;
/// use dashboard_core::display::transfer::madctl;
/// assert_eq!(
///     madctl(Orientation::Landscape),
///     0x60,
///     "row/column exchange and column reversal"
/// );
/// ```
#[must_use = "send the mode with MADCTL"]
#[inline]
pub const fn madctl(orientation: Orientation) -> u8 {
    match orientation {
        Orientation::Landscape => 0x60,
        Orientation::Portrait => 0x00,
        Orientation::LandscapeInverted => 0xA0,
        Orientation::PortraitInverted => 0xC0,
    }
}

/// One bus owner tracks the actual panel mode and last completed transfer.
impl !Copy for PanelState {}

/// Owned by the flusher. Register state and successfully completed pixels are
/// separate: a payload failure can leave MADCTL programmed but content unknown.
///
/// # Examples
///
/// ```
/// use dashboard_config::Orientation;
/// use dashboard_core::display::transfer::PanelState;
/// let state = PanelState::initialized(Orientation::Portrait);
/// assert_eq!(
///     state.completed_orientation(),
///     None,
///     "initialization has not painted RAM"
/// );
/// ```
#[derive(Debug)]
pub struct PanelState {
    /// Last known successful MADCTL mode; `None` after a failed mode command.
    programmed: Option<Orientation>,
    /// Last fully completed payload's mode; `None` during transfer/after failure.
    completed: Option<Orientation>,
}

impl PanelState {
    /// Successful controller initialization programs orientation but does not
    /// establish any valid pixel contents. The first update must be full.
    /// Returns tracking state for the already programmed `orientation`; does no I/O.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::Orientation;
    /// use dashboard_core::display::transfer::PanelState;
    /// let state = PanelState::initialized(Orientation::Portrait);
    /// assert_eq!(
    ///     state.programmed_orientation(),
    ///     Some(Orientation::Portrait),
    ///     "matching panel mode"
    /// );
    /// ```
    #[must_use = "keep programmed and completed geometry separate"]
    #[inline]
    pub const fn initialized(orientation: Orientation) -> Self {
        Self {
            programmed: Some(orientation),
            completed: None,
        }
    }

    /// Returns known register orientation, or `None` if a mode write left it uncertain.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::Orientation;
    /// use dashboard_core::display::transfer::PanelState;
    /// let state = PanelState::initialized(Orientation::Portrait);
    /// assert_eq!(
    ///     state.programmed_orientation(),
    ///     Some(Orientation::Portrait),
    ///     "register programmed"
    /// );
    /// ```
    #[must_use = "an unknown mode requires reprogramming"]
    #[inline]
    pub const fn programmed_orientation(&self) -> Option<Orientation> { self.programmed }

    /// Returns the fully completed pixel orientation, or `None` while contents are unknown.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::Orientation;
    /// use dashboard_core::display::transfer::PanelState;
    /// let state = PanelState::initialized(Orientation::Portrait);
    /// assert_eq!(
    ///     state.completed_orientation(),
    ///     None,
    ///     "partial updates blocked"
    /// );
    /// ```
    #[must_use = "require a full rewrite for unknown pixels"]
    #[inline]
    pub const fn completed_orientation(&self) -> Option<Orientation> { self.completed }
}

/// Admission or I/O error; only bus errors may follow partial panel mutation.
///
/// # Examples
///
/// ```
/// use core::pin::pin;
/// use core::task::{Context, Poll, Waker};
///
/// use dashboard_config::Orientation;
/// use dashboard_core::display::FrameBuffer;
/// use dashboard_core::display::damage::DamagePlan;
/// use dashboard_core::display::transfer::{
///     FlushError,
///     PanelState,
///     WireCapture,
///     flush_oriented_plan,
/// };
/// let mut context = Context::from_waker(Waker::noop());
/// let mut bytes = [0; 11];
/// let mut bus = WireCapture::new(&mut bytes);
/// let frame = FrameBuffer::new();
/// let plan = DamagePlan::full();
/// let mut state = PanelState::initialized(Orientation::Landscape);
/// let result = pin!(flush_oriented_plan(
///     &mut bus,
///     &mut state,
///     &frame,
///     &plan,
///     Orientation::Portrait,
///     || {}
/// ))
/// .poll(&mut context);
/// assert_eq!(
///     result,
///     Poll::Ready(Err(FlushError::GeometryMismatch)),
///     "plan is landscape"
/// );
/// assert!(bus.bytes().is_empty(), "rejected before MADCTL");
/// ```
#[derive(Debug, PartialEq, Eq)]
pub enum FlushError<E> {
    /// Logical plan dimensions disagree with the submitted orientation.
    GeometryMismatch,
    /// New/unknown pixel orientation requires exactly one full-frame plan.
    FullRewriteRequired,
    /// Underlying command or payload operation failed.
    Bus(
        /// Original bus error; state already records the resulting uncertainty.
        E,
    ),
}

/// Validate immutable frame metadata before any I/O. A mode change always
/// rewrites all RAM, even when its bytes equal the previous black frame.
///
/// Only the flusher calls this, after the preceding HAL payload has returned.
/// Cancellation is unsupported: the caller retains the request on failure.
/// Uses `bus` and updates `state` while transferring immutable `frame` according
/// to `plan` in `orientation`; `on_started` observes the first payload poll.
/// Returns admission errors before I/O, a bus error with completed pixels marked
/// unknown, or success with the orientation committed. Empty plans succeed only
/// when the same orientation already has valid completed contents.
///
/// # Errors
/// Return [`FlushError::GeometryMismatch`] or [`FlushError::FullRewriteRequired`]
/// before bus access, or [`FlushError::Bus`] after an attempted operation.
///
/// # Panics
/// Inherits the internal region invariant of [`flush_plan`].
///
/// # Examples
///
/// ```
/// use core::pin::pin;
/// use core::task::{Context, Poll, Waker};
///
/// use dashboard_config::Orientation;
/// use dashboard_core::display::FrameBuffer;
/// use dashboard_core::display::damage::DamagePlan;
/// use dashboard_core::display::transfer::{
///     FlushError,
///     PanelState,
///     WireCapture,
///     flush_oriented_plan,
/// };
/// let mut context = Context::from_waker(Waker::noop());
/// let mut bytes = [0; 11];
/// let mut bus = WireCapture::new(&mut bytes);
/// let frame = FrameBuffer::new();
/// let plan = DamagePlan::between(&frame, &frame);
/// let mut state = PanelState::initialized(Orientation::Landscape);
/// let result = pin!(flush_oriented_plan(
///     &mut bus,
///     &mut state,
///     &frame,
///     &plan,
///     Orientation::Landscape,
///     || {}
/// ))
/// .poll(&mut context);
/// assert_eq!(
///     result,
///     Poll::Ready(Err(FlushError::FullRewriteRequired)),
///     "no completed base"
/// );
/// assert!(bus.bytes().is_empty(), "rejected before MADCTL");
/// ```
#[inline]
pub async fn flush_oriented_plan<Bus, Notify>(
    bus: &mut Bus,
    state: &mut PanelState,
    frame: &FrameBuffer,
    plan: &DamagePlan,
    orientation: Orientation,
    on_started: Notify,
) -> Result<(), FlushError<Bus::Error>>
where
    Bus: PanelBus,
    Notify: FnOnce(),
{
    if plan.geometry() != orientation.geometry() {
        return Err(FlushError::GeometryMismatch);
    }
    let reprogram = state.programmed != Some(orientation);
    if (reprogram || state.completed != Some(orientation)) && !plan.is_full() {
        return Err(FlushError::FullRewriteRequired);
    }
    if plan.is_empty() {
        return Ok(());
    }
    state.completed = None;
    if reprogram {
        // Even a command-parameter failure leaves address mode uncertain.
        state.programmed = None;
        bus.command(0x36, &[madctl(orientation)])
            .await
            .map_err(FlushError::Bus)?;
        state.programmed = Some(orientation);
    }
    flush_plan(bus, frame, plan, on_started)
        .await
        .map_err(FlushError::Bus)?;
    state.completed = Some(orientation);
    Ok(())
}
