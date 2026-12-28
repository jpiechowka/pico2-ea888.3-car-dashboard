//! Preserve unexpected success details when testing rejection paths.
use core::fmt::Debug;
use core::panic::Location;

/// Require a rejection before inspecting the diagnostic.
pub trait Rejected {
    /// Exact error supplied by the operation.
    type Failure;

    /// Returns the error for comparison with the expected failure.
    ///
    /// # Errors
    /// Reports the caller and unexpected successful value when admission succeeded.
    #[track_caller]
    fn rejected(self) -> Result<Self::Failure, String>;
}

impl<Value, Failure> Rejected for Result<Value, Failure>
where
    Value: Debug,
{
    /// Original retained failure, including validation field and issue category.
    type Failure = Failure;

    /// Returns the exact rejected value.
    ///
    /// # Errors
    /// Includes unexpected success and the caller that required failure.
    #[track_caller]
    #[inline]
    fn rejected(self) -> Result<Failure, String> {
        match self {
            Err(failure) => Ok(failure),
            Ok(value) => Err(format!("{}: expected rejection, got {value:?}", Location::caller())),
        }
    }
}
