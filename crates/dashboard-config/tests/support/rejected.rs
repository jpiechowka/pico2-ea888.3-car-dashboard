//! Preserve unexpected success details when testing rejection paths.
extern crate alloc;

use core::fmt::Debug;
use core::panic::Location;

use self::alloc::format;
use self::alloc::string::String as FixtureMessage;

/// Require a rejection before inspecting the diagnostic.
pub(crate) trait Rejected {
    /// Exact error supplied by the operation.
    type Failure;

    /// Return the original error or report unexpected success, as checked by
    /// [`unexpected_success_identifies_the_actual_value`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-config/tests/ble.rs).
    ///
    /// # Errors
    /// Reports the caller and unexpected successful value when admission succeeded.
    #[track_caller]
    fn rejected(self) -> Result<Self::Failure, FixtureMessage>;
}

impl<Value, Failure> Rejected for Result<Value, Failure>
where
    Value: Debug,
{
    /// Original retained failure, including validation field and issue category.
    type Failure = Failure;

    /// Return the rejected value or expose the successful output as in
    /// [`unexpected_success_identifies_the_actual_value`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-config/tests/ble.rs).
    ///
    /// # Errors
    /// Includes unexpected success and the caller that required failure.
    #[track_caller]
    #[inline]
    fn rejected(self) -> Result<Failure, FixtureMessage> {
        match self {
            Err(failure) => Ok(failure),
            Ok(value) => Err(format!("{}: expected rejection, got {value:?}", Location::caller())),
        }
    }
}
