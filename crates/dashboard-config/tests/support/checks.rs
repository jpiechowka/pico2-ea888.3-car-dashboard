//! Preserve actual and expected observations and return the first mismatch.
use core::fmt::Debug;
use core::panic::Location;

/// Extract the value required by a fixture, retaining a diagnostic on failure.
pub trait Checked {
    /// Successful fixture type, including borrowed data.
    type Value;

    /// Returns the required value.
    ///
    /// # Errors
    /// Reports an absent value or the operation's original diagnostic at the caller.
    #[track_caller]
    fn checked(self) -> Result<Self::Value, String>;
}

impl<Value, Failure> Checked for Result<Value, Failure>
where
    Failure: Debug,
{
    /// Value produced by the successful operation.
    type Value = Value;

    /// Returns the operation result without losing its error context.
    ///
    /// # Errors
    /// Formats a rejected operation with the location that required success.
    #[track_caller]
    #[inline]
    fn checked(self) -> Result<Value, String> {
        let caller = Location::caller();
        self.map_err(|error| format!("{caller}: fixture operation failed: {error:?}"))
    }
}

impl<Value> Checked for Option<Value> {
    /// Required element or optional metadata.
    type Value = Value;

    /// Returns the required fixture element.
    ///
    /// # Errors
    /// Reports the caller location when the element is missing.
    #[track_caller]
    #[inline]
    fn checked(self) -> Result<Value, String> {
        let caller = Location::caller();
        self.ok_or_else(|| format!("{caller}: required fixture element is missing"))
    }
}

/// Return the failed expression, optional context and invocation site.
/// The condition is evaluated exactly once, including fallible fixture setup.
macro_rules! check {
    ($condition:expr $(,$context:literal $(,$argument:expr)*)? $(,)?) => {
        let passed: bool = $condition;
        if !passed {
            let details = [stringify!($condition), $(&format!($context $(,$argument)*))?].join(": ");
            return Err(format!("{}:{}: failed {details}",file!(),line!()));
        }
    };
}

/// Compare borrowed values once using the same equality operation as `assert_eq!`.
/// A mismatch returns the invocation site, exact actual and expected values and optional context.
macro_rules! check_eq {
    ($actual:expr,$expected:expr $(,$context:literal $(,$argument:expr)*)? $(,)?) => {
        match (&$actual,&$expected) {
            (observed,reference) => {
                if !(*observed == *reference) {
                    let details = [concat!(stringify!($actual)," == ",stringify!($expected)), $(&format!($context $(,$argument)*))?].join(": ");
                    return Err(format!("{}:{}: {details}: actual {observed:?}, expected {reference:?}",file!(),line!()));
                }
            }
        }
    };
}

pub(crate) use check;
pub(crate) use check_eq;
