//! Affine framebuffer leases and generation-checked ownership transitions.
//! The same token checks run on the device and in the host fault-injection tests.
use core::fmt;
use core::future::poll_fn;
use core::pin::pin;

use dashboard_config::Orientation;

use super::FrameBuffer;
use super::regions::DamagePlan;
use super::timing::RenderTrace;

/// Stable index of one of the two physical framebuffers; not a generation ID.
///
/// # Examples
///
/// ```
/// use dashboard_core::display::pipeline::BufferId;
/// assert_ne!(
///     BufferId::First.index(),
///     BufferId::Second.index(),
///     "distinct physical storage"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BufferId {
    /// First exclusively borrowed allocation, array index zero.
    First,
    /// Second exclusively borrowed allocation, array index one.
    Second,
}

impl BufferId {
    /// Returns the slot index in every two-buffer ownership table.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::pipeline::BufferId;
    /// assert_eq!(BufferId::Second.index(), 1, "second buffer");
    /// ```
    #[must_use = "select the matching framebuffer"]
    #[inline]
    pub const fn index(self) -> usize {
        match self {
            Self::First => 0,
            Self::Second => 1,
        }
    }
}

/// Identity of one render, preserved through queue, transfer and completion.
///
/// # Examples
///
/// ```
/// use dashboard_core::display::pipeline::{BufferId, FrameToken};
/// let first = FrameToken {
///     buffer: BufferId::First,
///     sequence: 1,
/// };
/// let later = FrameToken {
///     sequence: 3,
///     ..first
/// };
/// assert_ne!(first, later, "storage reuse is a different generation");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameToken {
    /// Allocation carrying this generation's pixels.
    pub buffer: BufferId,
    /// Globally increasing nonzero render ID; lifecycle allocation never wraps.
    pub sequence: u64,
}

/// Logical ownership; token equality rejects stale events after buffer reuse.
///
/// # Examples
///
/// ```
/// use dashboard_core::display::pipeline::{BufferId, BufferState, FrameLifecycle};
/// assert_eq!(
///     FrameLifecycle::new().state(BufferId::Second),
///     BufferState::Free,
///     "boot ownership"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BufferState {
    /// Available to begin a new render; pixel history is tracked separately.
    Free,
    /// Renderer may mutate this generation's lease.
    Rendering(
        /// Generation being produced.
        FrameToken,
    ),
    /// Render finished; may submit or discard without transfer.
    Ready(
        /// Completed render awaiting a queue decision.
        FrameToken,
    ),
    /// Submitted and no longer available to the renderer.
    Queued(
        /// Generation awaiting its payload-start observation.
        FrameToken,
    ),
    /// Payload future has been polled; lease remains held until completion.
    InFlight(
        /// Generation owned by the flusher.
        FrameToken,
    ),
    /// Faulted ownership retained indefinitely; blocks every further submission.
    Quarantined(
        /// Generation that cannot be safely reclaimed.
        FrameToken,
    ),
}

/// Rejected lifecycle operation; all failures leave ownership unchanged.
///
/// # Examples
///
/// ```
/// use dashboard_core::display::pipeline::{BufferId, FrameLifecycle, LifecycleError};
/// let mut lifecycle = FrameLifecycle::new();
/// assert!(lifecycle.begin(BufferId::First).is_ok(), "first claim");
/// assert_eq!(
///     lifecycle.begin(BufferId::First),
///     Err(LifecycleError::UnexpectedState),
///     "no double claim"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LifecycleError {
    /// State or exact token does not match the requested transition.
    UnexpectedState,
    /// Another queued, in-flight or quarantined generation occupies the transfer lane.
    Busy,
    /// No unused nonzero `u64` sequence remains.
    Exhausted,
}

/// There must be only one owner of each DMA lease and sequence transition.
impl !Copy for FrameLifecycle {}

/// Single-owner protocol checker; it does not move leases or perform hardware I/O.
///
/// # Examples
///
/// ```
/// use dashboard_core::display::pipeline::{BufferId, FrameLifecycle};
/// let mut lifecycle = FrameLifecycle::new();
/// let result = lifecycle.begin(BufferId::First).and_then(|token| {
///     lifecycle.ready(token)?;
///     lifecycle.queue(token)?;
///     lifecycle.started(token)?;
///     lifecycle.complete(token)
/// });
/// assert_eq!(result, Ok(()), "ordered ownership cycle");
/// ```
#[derive(Debug)]
pub struct FrameLifecycle {
    /// Current logical owner of A and B respectively.
    states: [BufferState; 2],
    /// Last issued ID, including discarded frames; zero before first render.
    last_sequence: u64,
}

impl Default for FrameLifecycle {
    /// Returns two free buffers with no issued generations.
    #[inline]
    fn default() -> Self { Self::new() }
}

impl FrameLifecycle {
    /// Returns the initial ownership table; first successful begin receives ID one.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::pipeline::{BufferId, FrameLifecycle};
    /// let mut lifecycle = FrameLifecycle::new();
    /// assert_eq!(
    ///     lifecycle
    ///         .begin(BufferId::Second)
    ///         .map(|token| token.sequence),
    ///     Ok(1),
    ///     "first sequence"
    /// );
    /// ```
    #[must_use = "retain the generation counter"]
    #[inline]
    pub const fn new() -> Self {
        Self {
            states: [BufferState::Free; 2],
            last_sequence: 0,
        }
    }

    /// Returns the current logical state of `buffer` without changing ownership.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::pipeline::{BufferId, BufferState, FrameLifecycle};
    /// let mut lifecycle = FrameLifecycle::new();
    /// let generation = lifecycle.begin(BufferId::First);
    /// assert_eq!(
    ///     generation.map(BufferState::Rendering),
    ///     Ok(lifecycle.state(BufferId::First)),
    ///     "acquired"
    /// );
    /// ```
    #[must_use = "inspect the current owner without transitioning"]
    #[inline]
    pub const fn state(
        &self,
        buffer: BufferId,
    ) -> BufferState {
        match buffer {
            BufferId::First => self.states[0],
            BufferId::Second => self.states[1],
        }
    }

    /// Return the sole mutable ownership slot for `buffer`. A is slot zero.
    /// See [overlapping leases](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/frame_pipeline.rs).
    const fn state_mut(
        &mut self,
        buffer: BufferId,
    ) -> &mut BufferState {
        match buffer {
            BufferId::First => &mut self.states[0],
            BufferId::Second => &mut self.states[1],
        }
    }

    /// Claims free `buffer` for rendering and returns a fresh token. Returns
    /// `UnexpectedState` if occupied or `Exhausted` before sequence overflow.
    ///
    /// # Errors
    /// An occupied buffer or exhausted counter cannot issue another token.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::pipeline::{BufferId, FrameLifecycle, LifecycleError};
    /// let mut lifecycle = FrameLifecycle::new();
    /// assert!(lifecycle.begin(BufferId::First).is_ok(), "free at boot");
    /// assert_eq!(
    ///     lifecycle.begin(BufferId::First),
    ///     Err(LifecycleError::UnexpectedState),
    ///     "already rendering"
    /// );
    /// ```
    #[inline]
    pub fn begin(
        &mut self,
        buffer: BufferId,
    ) -> Result<FrameToken, LifecycleError> {
        if self.state(buffer) != BufferState::Free {
            return Err(LifecycleError::UnexpectedState);
        }
        let sequence = self.last_sequence.checked_add(1).ok_or(LifecycleError::Exhausted)?;
        let token = FrameToken { buffer, sequence };
        *self.state_mut(buffer) = BufferState::Rendering(token);
        self.last_sequence = sequence;
        Ok(token)
    }

    /// Marks exactly the rendering `token` ready. Returns success or
    /// `UnexpectedState` without mutation for a stale/wrong-state token.
    ///
    /// # Errors
    /// Requires a matching rendering token. A repeated call cannot overwrite queued content.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::pipeline::{BufferId, FrameLifecycle, LifecycleError};
    /// let mut lifecycle = FrameLifecycle::new();
    /// let first = lifecycle.begin(BufferId::First);
    /// assert!(first.is_ok(), "claim A");
    /// if let Ok(token) = first {
    ///     assert_eq!(lifecycle.ready(token), Ok(()), "ready once");
    ///     assert_eq!(
    ///         lifecycle.ready(token),
    ///         Err(LifecycleError::UnexpectedState),
    ///         "reject duplicate"
    ///     );
    /// }
    /// ```
    #[inline]
    pub fn ready(
        &mut self,
        token: FrameToken,
    ) -> Result<(), LifecycleError> {
        self.transition(token, BufferState::Rendering(token), BufferState::Ready(token))
    }

    /// Queues ready `token`. Returns `Busy` while any transfer or quarantine
    /// exists, otherwise success or `UnexpectedState` for a mismatched token.
    ///
    /// # Errors
    /// A pending, active or quarantined transfer occupies the only lane. Otherwise the exact ready token is required.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::pipeline::{BufferId, FrameLifecycle, LifecycleError};
    /// let mut lifecycle = FrameLifecycle::new();
    /// let first = lifecycle.begin(BufferId::First);
    /// assert!(first.is_ok(), "claim A");
    /// if let Ok(token) = first {
    ///     assert_eq!(lifecycle.ready(token), Ok(()), "ready once");
    ///     assert_eq!(lifecycle.queue(token), Ok(()), "queue once");
    ///     assert_eq!(
    ///         lifecycle.queue(token),
    ///         Err(LifecycleError::Busy),
    ///         "reject duplicate"
    ///     );
    /// }
    /// ```
    #[inline]
    pub fn queue(
        &mut self,
        token: FrameToken,
    ) -> Result<(), LifecycleError> {
        if self.states.iter().any(|state| {
            matches!(
                state,
                BufferState::Queued(_) | BufferState::InFlight(_) | BufferState::Quarantined(_)
            )
        }) {
            return Err(LifecycleError::Busy);
        }
        self.transition(token, BufferState::Ready(token), BufferState::Queued(token))
    }

    /// Releases ready `token` without transfer. Returns success or
    /// `UnexpectedState`; queued/in-flight storage cannot be discarded.
    ///
    /// # Errors
    /// Only a matching ready token may be released without a transfer.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::pipeline::{BufferId, FrameLifecycle, LifecycleError};
    /// let mut lifecycle = FrameLifecycle::new();
    /// let first = lifecycle.begin(BufferId::First);
    /// assert!(first.is_ok(), "claim A");
    /// if let Ok(token) = first {
    ///     assert_eq!(lifecycle.ready(token), Ok(()), "ready once");
    ///     assert_eq!(lifecycle.discard(token), Ok(()), "discard once");
    ///     assert_eq!(
    ///         lifecycle.discard(token),
    ///         Err(LifecycleError::UnexpectedState),
    ///         "reject duplicate"
    ///     );
    /// }
    /// ```
    #[inline]
    pub fn discard(
        &mut self,
        token: FrameToken,
    ) -> Result<(), LifecycleError> {
        self.transition(token, BufferState::Ready(token), BufferState::Free)
    }

    /// Advances queued `token` after the payload-start observation. Returns
    /// success or `UnexpectedState` for stale, duplicate or out-of-order events.
    ///
    /// # Errors
    /// Only the exact queued generation can become in flight.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::pipeline::{BufferId, FrameLifecycle, LifecycleError};
    /// let mut lifecycle = FrameLifecycle::new();
    /// let first = lifecycle.begin(BufferId::First);
    /// assert!(first.is_ok(), "claim A");
    /// if let Ok(token) = first {
    ///     assert_eq!(lifecycle.ready(token), Ok(()), "ready once");
    ///     assert_eq!(lifecycle.queue(token), Ok(()), "queue once");
    ///     assert_eq!(lifecycle.started(token), Ok(()), "started once");
    ///     assert_eq!(
    ///         lifecycle.started(token),
    ///         Err(LifecycleError::UnexpectedState),
    ///         "reject duplicate"
    ///     );
    /// }
    /// ```
    #[inline]
    pub fn started(
        &mut self,
        token: FrameToken,
    ) -> Result<(), LifecycleError> {
        self.transition(token, BufferState::Queued(token), BufferState::InFlight(token))
    }

    /// Releases in-flight `token` after validated completion. Returns success
    /// or `UnexpectedState`; quarantine is deliberately not recoverable here.
    ///
    /// # Errors
    /// Only the exact in-flight generation can be released. Quarantine is terminal.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::pipeline::{BufferId, FrameLifecycle, LifecycleError};
    /// let mut lifecycle = FrameLifecycle::new();
    /// let first = lifecycle.begin(BufferId::First);
    /// assert!(first.is_ok(), "claim A");
    /// if let Ok(token) = first {
    ///     assert_eq!(lifecycle.ready(token), Ok(()), "ready once");
    ///     assert_eq!(lifecycle.queue(token), Ok(()), "queue once");
    ///     assert_eq!(lifecycle.started(token), Ok(()), "started once");
    ///     assert_eq!(lifecycle.complete(token), Ok(()), "complete once");
    ///     assert_eq!(
    ///         lifecycle.complete(token),
    ///         Err(LifecycleError::UnexpectedState),
    ///         "reject duplicate"
    ///     );
    /// }
    /// ```
    #[inline]
    pub fn complete(
        &mut self,
        token: FrameToken,
    ) -> Result<(), LifecycleError> {
        self.transition(token, BufferState::InFlight(token), BufferState::Free)
    }

    /// Permanently retains queued/in-flight `token` after a fault. Returns
    /// success or `UnexpectedState`; never cancels DMA or releases a lease.
    ///
    /// # Errors
    /// Rejects stale tokens and buffers outside the queued and in-flight phases.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::pipeline::{BufferId, FrameLifecycle, LifecycleError};
    /// let mut lifecycle = FrameLifecycle::new();
    /// let first = lifecycle.begin(BufferId::First);
    /// assert!(first.is_ok(), "claim A");
    /// if let Ok(token) = first {
    ///     assert_eq!(lifecycle.ready(token), Ok(()), "ready once");
    ///     assert_eq!(lifecycle.queue(token), Ok(()), "queue once");
    ///     assert_eq!(lifecycle.quarantine(token), Ok(()), "quarantine once");
    ///     assert_eq!(
    ///         lifecycle.quarantine(token),
    ///         Err(LifecycleError::UnexpectedState),
    ///         "reject duplicate"
    ///     );
    /// }
    /// ```
    #[inline]
    pub fn quarantine(
        &mut self,
        token: FrameToken,
    ) -> Result<(), LifecycleError> {
        match self.state(token.buffer) {
            BufferState::Queued(active) | BufferState::InFlight(active) if active == token => {
                *self.state_mut(token.buffer) = BufferState::Quarantined(token);
                Ok(())
            }
            BufferState::Free
            | BufferState::Ready(_)
            | BufferState::Rendering(_)
            | BufferState::Queued(_)
            | BufferState::InFlight(_)
            | BufferState::Quarantined(_) => Err(LifecycleError::UnexpectedState),
        }
    }

    /// Replaces the slot selected by `token` only if it equals `from`, with `to`.
    /// Returns success or `UnexpectedState`; callers supply token-bearing states.
    ///
    /// # Errors
    /// Stale sequence or unexpected state leaves the selected slot unchanged.
    /// See [duplicate and out-of-order events](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/frame_pipeline.rs).
    fn transition(
        &mut self,
        token: FrameToken,
        from: BufferState,
        to: BufferState,
    ) -> Result<(), LifecycleError> {
        let state = self.state_mut(token.buffer);
        if *state != from {
            return Err(LifecycleError::UnexpectedState);
        }
        *state = to;
        Ok(())
    }
}

/// An affine owner. Moving it into a request ends all renderer access.
///
/// # Examples
///
/// ```
/// use dashboard_core::display::FrameBuffer;
/// use dashboard_core::display::pipeline::{BufferId, FrameLease};
/// let mut first = FrameBuffer::new();
/// let mut second = FrameBuffer::new();
/// let [front, back] = FrameLease::pair(&mut first, &mut second);
/// assert_eq!(
///     (front.id(), back.id()),
///     (BufferId::First, BufferId::Second),
///     "disjoint labels"
/// );
/// ```
pub struct FrameLease<'pixels> {
    /// Allocation label assigned once when creating the pair.
    id: BufferId,
    /// Unique mutable borrow; moving the lease preserves this exclusivity.
    buffer: &'pixels mut FrameBuffer,
}

impl<'pixels> FrameLease<'pixels> {
    /// Borrows distinct `first` and `second` allocations exclusively and returns their
    /// A/B leases in that order; borrow checking excludes overlapping storage.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::FrameBuffer;
    /// use dashboard_core::display::pipeline::{BufferId, FrameLease};
    /// let mut first = FrameBuffer::new();
    /// let mut second = FrameBuffer::new();
    /// let [front, back] = FrameLease::pair(&mut first, &mut second);
    /// assert_eq!(front.id(), BufferId::First, "first");
    /// assert_eq!(back.id(), BufferId::Second, "second");
    /// ```
    #[inline]
    pub const fn pair(
        first: &'pixels mut FrameBuffer,
        second: &'pixels mut FrameBuffer,
    ) -> [Self; 2] {
        [
            Self {
                id: BufferId::First,
                buffer: first,
            },
            Self {
                id: BufferId::Second,
                buffer: second,
            },
        ]
    }

    /// Returns this lease's stable allocation label.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::FrameBuffer;
    /// use dashboard_core::display::pipeline::{BufferId, FrameLease};
    /// let mut first = FrameBuffer::new();
    /// let mut second = FrameBuffer::new();
    /// let [front, back] = FrameLease::pair(&mut first, &mut second);
    /// assert_ne!(front.id(), back.id(), "two allocations");
    /// assert_eq!(back.id(), BufferId::Second, "second");
    /// ```
    #[must_use = "keep the allocation label with the lease"]
    #[inline]
    pub const fn id(&self) -> BufferId { self.id }

    /// Returns the exclusively borrowed pixels for drawing before submission.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::FrameBuffer;
    /// use dashboard_core::display::pipeline::{BufferId, FrameLease};
    /// let mut first = FrameBuffer::new();
    /// let mut second = FrameBuffer::new();
    /// let [mut front, back] = FrameLease::pair(&mut first, &mut second);
    /// assert_eq!(front.id(), BufferId::First, "first");
    /// front.buffer().fill(42);
    /// assert_eq!(front.pixels().first(), Some(&42), "renderer writes A");
    /// assert_eq!(back.pixels().first(), Some(&0), "B stays clear");
    /// ```
    #[inline]
    pub const fn buffer(&mut self) -> &mut FrameBuffer { self.buffer }

    /// Returns read-only pixels, for example to compare a completed generation.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::FrameBuffer;
    /// use dashboard_core::display::pipeline::{BufferId, FrameLease};
    /// let mut first = FrameBuffer::new();
    /// let mut second = FrameBuffer::new();
    /// let [front, back] = FrameLease::pair(&mut first, &mut second);
    /// assert_eq!(front.id(), BufferId::First, "first");
    /// assert_eq!(back.pixels().len(), 153_600, "entire RGB565 plane");
    /// ```
    #[must_use = "compare only an owned generation"]
    #[inline]
    pub const fn pixels(&self) -> &FrameBuffer { self.buffer }

    /// Consumes the lease into a full landscape request for `token` with `trace`.
    /// Returns the immutable request with the same checks as in
    /// [`Self::submit_plan_in`]. Does not itself enqueue or validate lifecycle state.
    ///
    /// # Panics
    /// The token must name this buffer and render timing must be valid.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::FrameBuffer;
    /// use dashboard_core::display::pipeline::{FrameLease, FrameToken};
    /// use dashboard_core::display::telemetry::RenderTrace;
    /// let mut first = FrameBuffer::new();
    /// let mut second = FrameBuffer::new();
    /// let [front, _] = FrameLease::pair(&mut first, &mut second);
    /// let token = FrameToken {
    ///     buffer: front.id(),
    ///     sequence: 1,
    /// };
    /// let request = front.submit(token, RenderTrace::instant(10));
    /// assert!(request.plan().is_full(), "full-frame request");
    /// ```
    #[must_use = "retain the request until the transfer has completed"]
    #[inline]
    pub fn submit(
        self,
        token: FrameToken,
        trace: RenderTrace,
    ) -> FrameRequest<'pixels> {
        self.submit_plan(token, trace, DamagePlan::full())
    }

    /// Consumes the lease with `token`, `trace` and landscape `plan`. Returns the
    /// request, retaining the supplied plan until completion.
    ///
    /// # Panics
    /// The token and timing must match and the plan must be nonempty and landscape.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::FrameBuffer;
    /// use dashboard_core::display::damage::DamagePlan;
    /// use dashboard_core::display::pipeline::{FrameLease, FrameToken};
    /// use dashboard_core::display::telemetry::RenderTrace;
    /// let mut first = FrameBuffer::new();
    /// let mut second = FrameBuffer::new();
    /// let [front, _] = FrameLease::pair(&mut first, &mut second);
    /// let token = FrameToken {
    ///     buffer: front.id(),
    ///     sequence: 1,
    /// };
    /// let request = front.submit_plan(token, RenderTrace::instant(10), DamagePlan::full());
    /// assert_eq!(request.plan().bytes(), 153_600, "wire byte count");
    /// ```
    #[must_use = "retain the request until the transfer has completed"]
    #[inline]
    pub fn submit_plan(
        self,
        token: FrameToken,
        trace: RenderTrace,
        plan: DamagePlan,
    ) -> FrameRequest<'pixels> {
        self.submit_plan_in(token, trace, plan, Orientation::Landscape)
    }

    /// Returns an immutable request owning this lease, identified by `token`,
    /// timed by `trace`, with RGB565 regions in `plan` and fixed `orientation`.
    /// Lifecycle and sequence admission are separate.
    ///
    /// # Panics
    /// Rejects an empty or incompatible plan, wrong allocation or invalid render timing before handoff.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::Orientation;
    /// use dashboard_core::display::FrameBuffer;
    /// use dashboard_core::display::damage::DamagePlan;
    /// use dashboard_core::display::pipeline::{FrameLease, FrameToken};
    /// use dashboard_core::display::telemetry::RenderTrace;
    /// let mut first = FrameBuffer::new();
    /// let mut second = FrameBuffer::new();
    /// let [front, _] = FrameLease::pair(&mut first, &mut second);
    /// let token = FrameToken {
    ///     buffer: front.id(),
    ///     sequence: 1,
    /// };
    /// let mode = Orientation::Portrait;
    /// let request = front.submit_plan_in(
    ///     token,
    ///     RenderTrace::instant(10),
    ///     DamagePlan::full_in(mode.geometry()),
    ///     mode,
    /// );
    /// assert_eq!(request.orientation(), mode, "submitted orientation");
    /// ```
    #[must_use = "retain the request until the transfer has completed"]
    // Keep the orientation assertion and lease transfer together in the
    // core crate. The linked stack audit accounts for this exact owner.
    #[inline(never)]
    pub fn submit_plan_in(
        self,
        token: FrameToken,
        trace: RenderTrace,
        plan: DamagePlan,
        orientation: Orientation,
    ) -> FrameRequest<'pixels> {
        assert_eq!(
            plan.geometry(),
            orientation.geometry(),
            "frame orientation and plan geometry differ"
        );
        assert_eq!(self.id, token.buffer, "frame token belongs to another buffer");
        assert!(!plan.is_empty(), "empty plans must not be queued");
        assert_eq!(trace.validate(), Ok(()), "invalid render timing");
        FrameRequest {
            lease: self,
            token,
            trace,
            plan,
            orientation,
        }
    }
}

/// Read-only transfer ownership. Borrow checking prevents reclaiming while a
/// future borrows pixels, but does not prove DMA stopped after dropping a future.
///
/// The device retains the request on timeout/failure instead of canceling it.
///
/// # Examples
///
/// ```
/// use dashboard_core::display::FrameBuffer;
/// use dashboard_core::display::pipeline::{FrameLease, FrameRequest, FrameToken};
/// use dashboard_core::display::telemetry::RenderTrace;
/// let mut first = FrameBuffer::new();
/// let mut second = FrameBuffer::new();
/// let [front, _] = FrameLease::pair(&mut first, &mut second);
/// let token = FrameToken {
///     buffer: front.id(),
///     sequence: 1,
/// };
/// let request: FrameRequest<'_> = front.submit(token, RenderTrace::instant(10));
/// assert_eq!(request.token(), token, "same generation");
/// ```
pub struct FrameRequest<'pixels> {
    /// Unique buffer owner, unavailable for mutation while this request exists.
    lease: FrameLease<'pixels>,
    /// Exact generation carried by start/completion messages.
    token: FrameToken,
    /// Validated render timing captured before enqueue.
    trace: RenderTrace,
    /// Nonempty immutable regions and geometry.
    plan: DamagePlan,
    /// Address mode fixed at submission, independent of subsequent UI changes.
    orientation: Orientation,
}

impl<'pixels> FrameRequest<'pixels> {
    /// Returns the immutable buffer/generation identity.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::FrameBuffer;
    /// use dashboard_core::display::pipeline::{FrameLease, FrameToken};
    /// use dashboard_core::display::telemetry::RenderTrace;
    /// let mut first = FrameBuffer::new();
    /// let mut second = FrameBuffer::new();
    /// let [front, _] = FrameLease::pair(&mut first, &mut second);
    /// let token = FrameToken {
    ///     buffer: front.id(),
    ///     sequence: 1,
    /// };
    /// let request = front.submit(token, RenderTrace::instant(10));
    /// assert_eq!(
    ///     request.token(),
    ///     token,
    ///     "match completion to this exact generation"
    /// );
    /// ```
    #[must_use = "match completion to this exact generation"]
    #[inline]
    pub const fn token(&self) -> FrameToken { self.token }

    /// Returns the submitted address mode, including mounting inversion.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::FrameBuffer;
    /// use dashboard_core::display::pipeline::{FrameLease, FrameToken};
    /// use dashboard_core::display::telemetry::RenderTrace;
    /// let mut first = FrameBuffer::new();
    /// let mut second = FrameBuffer::new();
    /// let [front, _] = FrameLease::pair(&mut first, &mut second);
    /// let token = FrameToken {
    ///     buffer: front.id(),
    ///     sequence: 1,
    /// };
    /// let request = front.submit(token, RenderTrace::instant(10));
    /// assert_eq!(
    ///     request.orientation(),
    ///     dashboard_config::Orientation::Landscape,
    ///     "apply the captured orientation"
    /// );
    /// ```
    #[must_use = "apply the captured orientation"]
    #[inline]
    pub const fn orientation(&self) -> Orientation { self.orientation }

    /// Returns the render's timing and optional input/sample observations.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::FrameBuffer;
    /// use dashboard_core::display::pipeline::{FrameLease, FrameToken};
    /// use dashboard_core::display::telemetry::RenderTrace;
    /// let mut first = FrameBuffer::new();
    /// let mut second = FrameBuffer::new();
    /// let [front, _] = FrameLease::pair(&mut first, &mut second);
    /// let token = FrameToken {
    ///     buffer: front.id(),
    ///     sequence: 1,
    /// };
    /// let request = front.submit(token, RenderTrace::instant(10));
    /// assert_eq!(
    ///     request.trace().end_us,
    ///     10,
    ///     "keep the original microsecond trace"
    /// );
    /// ```
    #[must_use = "keep the original microsecond trace"]
    #[inline]
    pub const fn trace(&self) -> RenderTrace { self.trace }

    /// Returns the immutable transfer plan borrowed from this request.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::FrameBuffer;
    /// use dashboard_core::display::pipeline::{FrameLease, FrameToken};
    /// use dashboard_core::display::telemetry::RenderTrace;
    /// let mut first = FrameBuffer::new();
    /// let mut second = FrameBuffer::new();
    /// let [front, _] = FrameLease::pair(&mut first, &mut second);
    /// let token = FrameToken {
    ///     buffer: front.id(),
    ///     sequence: 1,
    /// };
    /// let request = front.submit(token, RenderTrace::instant(10));
    /// assert_eq!(request.plan().bytes(), 153_600, "send all selected pixels");
    /// ```
    #[must_use = "send all selected pixels"]
    #[inline]
    pub const fn plan(&self) -> &DamagePlan { &self.plan }

    /// Returns read-only pixel bytes, retaining ownership for the borrow's lifetime.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::FrameBuffer;
    /// use dashboard_core::display::pipeline::{FrameLease, FrameToken};
    /// use dashboard_core::display::telemetry::RenderTrace;
    /// let mut first = FrameBuffer::new();
    /// let mut second = FrameBuffer::new();
    /// let [front, _] = FrameLease::pair(&mut first, &mut second);
    /// let token = FrameToken {
    ///     buffer: front.id(),
    ///     sequence: 1,
    /// };
    /// let request = front.submit(token, RenderTrace::instant(10));
    /// assert_eq!(
    ///     request.pixels().first(),
    ///     Some(&0),
    ///     "retain the immutable pixel borrow"
    /// );
    /// ```
    #[must_use = "retain the immutable pixel borrow"]
    #[inline]
    pub const fn pixels(&self) -> &FrameBuffer { self.lease.buffer }

    /// Consumes the request and returns mutable ownership. The caller must first
    /// establish transfer completion; this method performs no DMA/lifecycle check.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::FrameBuffer;
    /// use dashboard_core::display::pipeline::{FrameLease, FrameToken};
    /// use dashboard_core::display::telemetry::RenderTrace;
    /// let mut first = FrameBuffer::new();
    /// let mut second = FrameBuffer::new();
    /// let [front, _] = FrameLease::pair(&mut first, &mut second);
    /// let token = FrameToken {
    ///     buffer: front.id(),
    ///     sequence: 1,
    /// };
    /// let request = front.submit(token, RenderTrace::instant(10));
    /// assert_eq!(
    ///     request.into_lease().id(),
    ///     token.buffer,
    ///     "reuse only after confirming completion"
    /// );
    /// ```
    #[must_use = "reuse only after confirming completion"]
    #[inline]
    pub fn into_lease(self) -> FrameLease<'pixels> { self.lease }
}

/// Polls `future` and invokes `callback` once immediately after its first poll,
/// including an immediately ready result; returns the unchanged future output.
///
/// Dropping this wrapper drops `future`; cancellation safety is inherited from it.
/// The [RP HAL 0.10.0 SPI write](https://docs.rs/embassy-rp/0.10.0/src/embassy_rp/spi.rs.html#467-492) arms DMA before its first Pending; this wrapper
/// alone makes no such guarantee for arbitrary futures. Recheck HAL upgrades.
///
/// # Examples
///
/// ```
/// use core::cell::Cell;
/// use core::future::{Future as _, ready};
/// use core::pin::pin;
/// use core::task::{Context, Poll, Waker};
///
/// use dashboard_core::display::pipeline::after_first_poll;
/// let called = Cell::new(false);
/// let mut transfer = pin!(after_first_poll(ready(7_u8), || called.set(true)));
/// assert!(!called.get(), "no notification before poll");
/// let mut context = Context::from_waker(Waker::noop());
/// assert_eq!(
///     transfer.as_mut().poll(&mut context),
///     Poll::Ready(7),
///     "same output"
/// );
/// assert!(called.get(), "first poll reported");
/// ```
#[inline]
pub async fn after_first_poll<Transfer, Notify>(
    future: Transfer,
    callback: Notify,
) -> Transfer::Output
where
    Transfer: Future,
    Notify: FnOnce(),
{
    let mut transfer = pin!(future);
    let mut start = Some(callback);
    poll_fn(|cx| {
        let result = transfer.as_mut().poll(cx);
        if let Some(notify) = start.take() {
            notify();
        }
        result
    })
    .await
}

impl fmt::Debug for FrameLease<'_> {
    /// Report allocation identity without reading a DMA-owned buffer.
    ///
    /// # Errors
    ///
    /// Returns any error writing this summary to `f`.
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("FrameLease")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for FrameRequest<'_> {
    /// Report request identity and address mode without inspecting pixel storage.
    ///
    /// # Errors
    ///
    /// Returns any error writing this summary to `f`.
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("FrameRequest")
            .field("token", &self.token)
            .field("orientation", &self.orientation)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
/// Sequence-boundary regression for non-reusable generation identities.
mod tests {
    use super::{BufferId, BufferState, FrameLifecycle, LifecycleError};
    /// Returns unit after checking the final ID is usable and overflow preserves
    /// the other free slot.
    ///
    /// # Panics
    /// Fails if the last identifier cannot be used once or a sequence aliases.
    #[test]
    fn sequence_exhaustion_does_not_alias_an_old_frame() {
        let mut lifecycle = FrameLifecycle {
            states: [BufferState::Free; 2],
            last_sequence: u64::MAX - 1,
        };
        assert_eq!(
            lifecycle.begin(BufferId::First).map(|token| token.sequence),
            Ok(u64::MAX),
            "last sequence"
        );
        assert_eq!(lifecycle.begin(BufferId::Second), Err(LifecycleError::Exhausted));
        assert_eq!(lifecycle.state(BufferId::Second), BufferState::Free);
    }
}
