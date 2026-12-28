//! Portable connection supervision, shared with native lifecycle regressions.
use core::pin::pin;

use embassy_futures::select::{Either, select};

/// Synchronous runner failure latch before cancelling a competing operation.
#[path = "terminal_latch.rs"]
pub mod terminal_latch;
pub(crate) use self::terminal_latch::latch_completion;

/// Runs `startup`, then lends its successful client to `run`, while polling `events`
/// throughout. Returns the work result when work and events are both ready.
///
/// The losing future is dropped before return.
/// Callers must make losing futures cancellation-safe and perform connection
/// cleanup afterward; a returned success does not acknowledge disconnection.
/// The successful startup value stays here across callback suspension and drops
/// after the callback. If that value is a client reference, the caller retains
/// the actual owner and must drop it after this future and before link cleanup.
/// No owned startup value enters the callback future.
///
/// # Errors
/// Returns the startup or work failure, or the competing event failure if that side wins.
pub(crate) async fn inspect_with_events<C, T, E>(
    startup: impl Future<Output = Result<C, E>>,
    run: impl AsyncFnOnce(&C) -> Result<T, E>,
    events: impl Future<Output = E>,
) -> Result<T, E> {
    let work = pin!(async {
        let client = startup.await?;
        run(&client).await
    });
    // Work wins simultaneous readiness, retaining the operation's stage/range.
    // The event consumer is already active while MTU startup is suspended.
    match select(work, events).await {
        Either::First(result) => result,
        Either::Second(error) => Err(error),
    }
}
