//! Keep the live Criterion receiver across a sequence of registrations. Standalone
//! fixture tests collect names instead, without running a statistical measurement.
use core::fmt::Debug;
use core::hint::black_box;
use core::panic::Location;

use criterion::measurement::WallTime;
use criterion::{Bencher, BenchmarkGroup, Criterion};

/// A Criterion destination whose registration retains its mutable borrow for the next case.
pub(super) trait Target {
    /// Registers `work` under `name`, returning the same live receiver.
    fn register(
        &mut self,
        name: &str,
        work: impl FnMut(&mut Bencher<'_>),
    ) -> &mut Self;
}

impl Target for Criterion {
    /// Register `work` as standalone `name` and return the live Criterion runner.
    fn register(
        &mut self,
        name: &str,
        work: impl FnMut(&mut Bencher<'_>),
    ) -> &mut Self {
        self.bench_function(name, work)
    }
}

impl Target for BenchmarkGroup<'_, WallTime> {
    /// Register `work` as `name` inside this group and return the group borrow.
    fn register(
        &mut self,
        name: &str,
        work: impl FnMut(&mut Bencher<'_>),
    ) -> &mut Self {
        self.bench_function(name, work)
    }
}

/// A live benchmark sequence or a catalogue of the same submitted case names.
pub(super) struct Series<'run, T> {
    /// When present, each registration returns exclusive access for the next one.
    receiver: Option<&'run mut T>,
    /// Standalone libtest roots inspect the workload list without starting a timing run.
    names: Vec<String>,
}

impl<'run, T: Target> Series<'run, T> {
    /// Returns a series tied to the live `receiver`, or a name catalogue for fixture verification.
    pub(super) const fn new(receiver: Option<&'run mut T>) -> Self {
        Self {
            receiver,
            names: Vec::new(),
        }
    }

    /// Apply a group configuration `step` to a live receiver, retaining the returned borrow.
    pub(super) fn configure(
        &mut self,
        step: impl FnOnce(&'run mut T) -> &'run mut T,
    ) {
        self.receiver = self.receiver.take().map(step);
    }

    /// Submit `work` for this `id`, keeping its full name for catalogue runs.
    pub(super) fn bench_function(
        &mut self,
        id: impl AsRef<str>,
        work: impl FnMut(&mut Bencher<'_>),
    ) {
        let name = id.as_ref();
        let (live, names) = self.parts();
        if live.is_none() {
            names.push(name.to_owned());
        }
        self.configure(|receiver| receiver.register(name, work));
    }

    /// Returns separate borrows of the optional live receiver and names for nested registration.
    pub(super) fn parts(&mut self) -> (Option<&mut T>, &mut Vec<String>) {
        (self.receiver.as_deref_mut(), &mut self.names)
    }
}

/// Attach the exact fixture operation's location to a missing value or rejected command.
pub(super) trait Fixture {
    /// Value required to finish fixture construction or one iteration.
    type Output;
    /// Return the successful value for the next operation in the same workload.
    ///
    /// # Errors
    /// Retains the caller's location and the underlying diagnostic on failure.
    #[track_caller]
    fn checked(self) -> Result<Self::Output, String>;
}

impl<Value, Failure> Fixture for Result<Value, Failure>
where
    Failure: Debug,
{
    /// Value produced by the successful fixture operation.
    type Output = Value;

    /// Return the value with no formatting or allocation on success.
    ///
    /// # Errors
    /// Includes the actual rejected operation's diagnostic and its caller.
    #[track_caller]
    #[inline]
    fn checked(self) -> Result<Value, String> {
        let caller = Location::caller();
        self.map_err(|reason| format!("{caller}: fixture rejected: {reason:?}"))
    }
}
impl<Value> Fixture for Option<Value> {
    /// Required element of a bounded input, queue or protocol exchange.
    type Output = Value;

    /// Return the present value without cloning it.
    ///
    /// # Errors
    /// A missing sample, element or response reports the original caller's location.
    #[track_caller]
    #[inline]
    fn checked(self) -> Result<Value, String> {
        let caller = Location::caller();
        self.ok_or_else(|| format!("{caller}: required fixture value absent"))
    }
}

/// Run `operation` once and pass its success value through the optimizer barrier before dropping it inside
/// the timed iteration.
///
/// Criterion 0.8.2 applies its own barrier to the returned unit. The payload passes
/// through this barrier directly, without a result discriminant.
///
/// # Panics
/// A rejected operation fails the fixture with the original diagnostic.
#[inline]
#[track_caller]
pub(super) fn measured<Value, Operation>(operation: Operation)
where
    Operation: FnOnce() -> Result<Value, String>,
{
    let outcome = operation();
    assert_eq!(outcome.as_ref().err(), None, "benchmark fixture rejected");
    if let Ok(value) = outcome {
        drop(black_box(value));
    }
}

/// Returns success when borrowed `output` equals `reference` without copying either frame. `check`
/// identifies the comparison in diagnostics.
///
/// # Errors
/// A mismatch reports the check, caller and both observed values.
#[track_caller]
pub(super) fn compare<Value>(
    output: &Value,
    reference: &Value,
    check: &str,
) -> Result<(), String>
where
    Value: PartialEq + Debug,
{
    if output == reference {
        Ok(())
    } else {
        Err(format!(
            "{}: {check}: actual {output:?}, expected {reference:?}",
            Location::caller()
        ))
    }
}
