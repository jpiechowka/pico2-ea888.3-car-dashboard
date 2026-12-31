//! One storage owner, one bounded flash operation per ticket. Never cancel run().
use core::cell::RefCell;
use core::future::pending;
use core::sync::atomic::{AtomicBool, Ordering};

use dashboard_core::health::MaintenanceTicket;
use dashboard_core::maintenance::{Command, Error as GateError, Gate, Owner, PREPARE_MS, Request};
use dashboard_pico2::flash_guard;
use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::channel::Channel;
use embassy_time::{Instant, Timer};

use crate::bridge;

/// Shared generation/phase barrier requiring UI, encoder and radio acknowledgement.
static GATE: Mutex<CriticalSectionRawMutex, RefCell<Gate>> = Mutex::new(RefCell::new(Gate::with_radio(true)));
/// Stops core1 from admitting another frame while core0 drains queued transfers.
pub(crate) static FRAME_INHIBIT: AtomicBool = AtomicBool::new(false);
/// Core1 acknowledged observing frame inhibition before acquiring another buffer.
pub(crate) static UI_QUIET: AtomicBool = AtomicBool::new(false);
/// Sole storage owner's request to the watchdog supervisor.
pub(crate) enum HealthRequest {
    /// Grant a finite ticket after ordinary health/display checks.
    Begin,
    /// Return the unique ticket after all owners resume.
    End(
        /// Move-only supervisor grant retained across mutation and restoration.
        MaintenanceTicket,
    ),
}
/// Supervisor acknowledgement paired with a storage-owner request.
pub(crate) enum HealthReply {
    /// Exactly one entry feed occurred and mutation preparation may begin.
    Begun(
        /// Finite grant; feeds remain suspended while it is outstanding.
        MaintenanceTicket,
    ),
    /// Matching ticket ended and ordinary progress policy resumes.
    Ended,
}
/// One outstanding request; another requester violates exclusive storage ownership.
pub(crate) static HEALTH_REQUEST: Channel<CriticalSectionRawMutex, HealthRequest, 1> = Channel::new();
/// One acknowledgement awaiting the storage task's receive.
static HEALTH_REPLY: Channel<CriticalSectionRawMutex, HealthReply, 1> = Channel::new();

/// Publishes supervisor `reply` to the sole outstanding request.
///
/// # Panics
/// A previous unconsumed acknowledgement violates exclusive ownership.
pub(crate) fn reply(reply: HealthReply) {
    assert!(HEALTH_REPLY.try_send(reply).is_ok(), "unconsumed maintenance reply");
}
/// Returns current Park/Resume generation or None outside the active barrier.
fn command() -> Option<Command> { GATE.lock(|gate| gate.borrow().command()) }
/// Records `success` for `owner` at exact `command` generation/phase; the shared
/// gate checks stale, duplicate and failed acknowledgements.
///
/// Return true
/// only when this observation was recorded, including an explicit failure.
fn acknowledge(
    command: Command,
    owner: Owner,
    success: bool,
) -> bool {
    GATE.lock(|gate| gate.borrow_mut().acknowledge(command, owner, success))
}
/// Returns whether `request` still owns the write phase at current milliseconds;
/// invalid timing may latch a shared gate failure instead of authorizing mutation.
pub(crate) fn writing(request: Request) -> bool {
    GATE.lock(|gate| gate.borrow_mut().writing(request, Instant::now().as_millis()).is_ok())
}

/// The UI owner invokes this before taking a framebuffer; radio only after its
/// complete PIO/DMA bus transaction; encoder only between complete I2C iterations.
///
/// `owner` identifies the participant, `last` suppresses duplicate resumes, and
/// `ready` checks its live hardware/interrupt preconditions. Parks until Resume,
/// updates `last`, then acknowledges; do not cancel while the owner is parked.
async fn boundary(
    owner: Owner,
    last: &mut Option<Request>,
    ready: fn() -> bool,
) {
    let Some(current) = command() else {
        return;
    };
    let request = match current {
        Command::Park(ticket) | Command::Resume(ticket) => ticket,
    };
    if *last == Some(request) {
        return;
    }
    let mut recorded = false;
    while command() == Some(Command::Park(request)) {
        let valid = Instant::now()
            .as_millis()
            .checked_sub(request.started_ms())
            .is_some_and(|elapsed| elapsed <= PREPARE_MS);
        if !recorded && (ready() || !valid) {
            recorded = acknowledge(Command::Park(request), owner, valid);
        }
        Timer::after_millis(1).await;
    }
    if acknowledge(Command::Resume(request), owner, true) {
        *last = Some(request);
    }
}
/// Parks the core1 UI using `last` to suppress repeats; requires the core1 FIFO
/// lockout IRQ to remain available. Call before taking a framebuffer.
pub(crate) async fn ui_boundary(last: &mut Option<Request>) {
    boundary(Owner::Acquisition, last, flash_guard::core1_ready).await;
}
/// Parks the encoder between full I2C iterations, tracking resumed requests in
/// `last`; admission requires unmasked IRQs and idle/empty I2C0.
pub(crate) async fn input_boundary(last: &mut Option<Request>) {
    boundary(Owner::Input, last, || {
        flash_guard::interrupt_ready() && flash_guard::i2c_idle()
    })
    .await;
}
/// Parks radio after a complete bus transaction, tracking generations in `last`;
/// its caller must retain bus ownership and supply only quiescent boundaries.
pub(crate) async fn radio_boundary(last: &mut Option<Request>) {
    boundary(Owner::Radio, last, flash_guard::interrupt_ready).await;
}

#[derive(Debug)]
/// Failed display drain, owner/deadline barrier, or synchronous flash operation.
pub(crate) enum Error<E> {
    /// Display/UI did not quiesce within the 400 ms preparation window.
    Drain,
    /// Shared phase, ownership or elapsed-time admission failure.
    Gate(
        /// Original barrier rejection, including post-operation expiry.
        GateError,
    ),
    /// Caller-specific flash mutation failure.
    Operation(
        /// Unmodified operation error after entering the write phase.
        E,
    ),
}

/// Stops new frames and requests watchdog recovery for a broken barrier with `error`.
///
/// Never returns. The storage owner keeps its lease and cannot reuse a ticket.
/// A mismatched reply cannot prove a ticket was granted, so explicitly request reset.
async fn stop_storage(error: GateError) -> ! {
    bridge::RESET_REQUESTED.store(true, Ordering::Release);
    probe_log!(error, "probe.flash barrier failed {=str}; watchdog recovery", error.label());
    pending().await
}

/// Drains the display and invokes synchronous `operation` once on an admitted ticket.
/// Returns its result only after owner restoration and fresh progress.
///
/// # Errors
/// A display drain timeout or failed preparation prevents mutation. A deadline
/// crossed during mutation takes precedence over its error. Never cancel this
/// future. Failed restoration leaves the watchdog ticket outstanding.
///
/// # Panics
/// An overlapping request or occupied supervisor mailbox violates exclusive ownership.
pub(crate) async fn run<E>(operation: impl FnOnce(Request) -> Result<(), E>) -> Result<(), Error<E>> {
    assert!(
        !FRAME_INHIBIT.swap(true, Ordering::SeqCst),
        "overlapping flash admission"
    );
    let start = Instant::now().as_millis();
    while !UI_QUIET.load(Ordering::SeqCst) || !bridge::READY.is_empty() || bridge::DISPLAY_ACTIVE.load(Ordering::SeqCst)
    {
        if Instant::now().as_millis().saturating_sub(start) > PREPARE_MS {
            FRAME_INHIBIT.store(false, Ordering::SeqCst);
            return Err(Error::Drain);
        }
        Timer::after_millis(1).await;
    }
    assert!(
        HEALTH_REQUEST.try_send(HealthRequest::Begin).is_ok(),
        "outstanding maintenance request"
    );
    let HealthReply::Begun(ticket) = HEALTH_REPLY.receive().await else {
        stop_storage(GateError::State).await;
    };
    let request = match GATE.lock(|gate| gate.borrow_mut().begin(&ticket)) {
        Ok(admitted) => admitted,
        Err(error) => stop_storage(error).await,
    };
    let result = write_once(request, operation).await;
    if let Err(error) = GATE.lock(|gate| gate.borrow_mut().release(request)) {
        stop_storage(error).await;
    }
    loop {
        match GATE.lock(|gate| gate.borrow_mut().resumed(Instant::now().as_millis())) {
            Ok(true) => break,
            Ok(false) => Timer::after_millis(1).await,
            // A failed resume is terminal even before the watchdog's maintenance
            // allowance expires. Retain the ticket and request fast red immediately.
            Err(error) => stop_storage(error).await,
        }
    }
    if let Err(error) = GATE.lock(|gate| gate.borrow_mut().finish(request, Instant::now().as_millis())) {
        stop_storage(error).await;
    }
    assert!(
        HEALTH_REQUEST.try_send(HealthRequest::End(ticket)).is_ok(),
        "outstanding maintenance end"
    );
    if !matches!(HEALTH_REPLY.receive().await, HealthReply::Ended) {
        stop_storage(GateError::State).await;
    }
    let previous = progress();
    FRAME_INHIBIT.store(false, Ordering::SeqCst);
    // ProgressMonitor also enforces this. Wait for actual new useful owner work
    // before another journal page may request a watchdog exception.
    while progress().iter().zip(previous).any(|(now, old)| *now == old) {
        Timer::after_millis(1).await;
    }
    result
}
/// Returns independent wrapping encoder/UI/button liveness sequences; each must
/// change after restoration before another journal operation can request a ticket.
fn progress() -> [u32; 3] {
    [
        bridge::ENCODER_PROGRESS.load(Ordering::Relaxed),
        bridge::UI_PROGRESS.load(Ordering::Relaxed),
        bridge::INPUT_PROGRESS.load(Ordering::Relaxed),
    ]
}

/// Waits for every participant to park for `request`, then returns the result of
/// exactly one synchronous `operation`. The caller must release even on failure.
///
/// # Errors
/// A late or rejected park blocks mutation. Failure after the write may mean
/// partial effects. The post-write gate check takes precedence over that result.
async fn write_once<E>(
    request: Request,
    operation: impl FnOnce(Request) -> Result<(), E>,
) -> Result<(), Error<E>> {
    loop {
        match GATE.lock(|gate| gate.borrow_mut().ready(Instant::now().as_millis())) {
            Ok(true) => {
                if let Err(error) = GATE.lock(|gate| gate.borrow_mut().begin_write(Instant::now().as_millis())) {
                    return Err(Error::Gate(error));
                }
                let result = operation(request).map_err(Error::Operation);
                if let Err(error) = GATE.lock(|gate| gate.borrow_mut().writing(request, Instant::now().as_millis())) {
                    return Err(Error::Gate(error));
                }
                return result;
            }
            Ok(false) => Timer::after_millis(1).await,
            Err(error) => return Err(Error::Gate(error)),
        }
    }
}
