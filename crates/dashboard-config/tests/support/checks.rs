//! Preserve actual and expected observations and return the first mismatch.
extern crate alloc;

use core::fmt::Debug;
use core::panic::Location;

use self::alloc::format;
use self::alloc::string::String as FixtureMessage;

/// Extract the value required by a fixture, retaining a diagnostic on failure.
pub(crate) trait Checked {
    /// Successful fixture type, including borrowed data.
    type Value;

    /// Return a present value or identify a missing fixture as in
    /// [`fixture_errors_point_to_the_caller`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-config/tests/support/fixtures.rs).
    ///
    /// # Errors
    /// Reports an absent value or the operation's original diagnostic at the caller.
    #[track_caller]
    fn checked(self) -> Result<Self::Value, FixtureMessage>;
}

impl<Value, Failure> Checked for Result<Value, Failure>
where
    Failure: Debug,
{
    /// Value produced by the successful operation.
    type Value = Value;

    /// Return the operation result with its original failure detail as in
    /// [`fixture_errors_point_to_the_caller`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-config/tests/support/fixtures.rs).
    ///
    /// # Errors
    /// Formats a rejected operation with the location that required success.
    #[track_caller]
    #[inline]
    fn checked(self) -> Result<Value, FixtureMessage> {
        let caller = Location::caller();
        self.map_err(|error| format!("{caller}: fixture operation failed: {error:?}"))
    }
}

impl<Value> Checked for Option<Value> {
    /// Required element or optional metadata.
    type Value = Value;

    /// Return the element or report the missing caller input as in
    /// [`fixture_errors_point_to_the_caller`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-config/tests/support/fixtures.rs).
    ///
    /// # Errors
    /// Reports the caller location when the element is missing.
    #[track_caller]
    #[inline]
    fn checked(self) -> Result<Value, FixtureMessage> {
        let caller = Location::caller();
        self.ok_or_else(|| format!("{caller}: required fixture element is missing"))
    }
}

/// Return the failed expression, optional context and invocation site.
/// The condition is evaluated exactly once, including fallible fixture setup.
///
/// False conditions return the displayed expression and seed as in
/// [`failed_condition_preserves_context`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-config/tests/support/fixtures.rs).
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
///
/// The expected and observed counters are preserved in
/// [`comparison_reports_both_values`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-config/tests/support/fixtures.rs).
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
