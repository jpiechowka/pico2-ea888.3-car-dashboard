//! Keep the live Criterion receiver across a sequence of registrations. Standalone
//! fixture tests collect names instead, without running a statistical measurement.
use criterion::measurement::WallTime;
use criterion::{Bencher, BenchmarkGroup, Criterion};

/// A Criterion destination whose registration retains its mutable borrow for the next case.
pub(crate) trait Target {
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
pub(crate) struct Series<'run, T> {
    /// When present, each registration returns exclusive access for the next one.
    receiver: Option<&'run mut T>,
    /// Standalone libtest roots inspect the workload list without starting a timing run.
    names: Vec<String>,
}

impl<'run, T: Target> Series<'run, T> {
    /// Returns a series tied to the live `receiver`, or a name catalogue for fixture verification.
    pub(crate) const fn new(receiver: Option<&'run mut T>) -> Self {
        Self {
            receiver,
            names: Vec::new(),
        }
    }

    /// Apply a group configuration `step` to a live receiver, retaining the returned borrow.
    pub(crate) fn configure(
        &mut self,
        step: impl FnOnce(&'run mut T) -> &'run mut T,
    ) {
        self.receiver = self.receiver.take().map(step);
    }

    /// Submit `work` for this `id`, keeping its full name for catalogue runs.
    pub(crate) fn bench_function(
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
    pub(crate) fn parts(&mut self) -> (Option<&mut T>, &mut Vec<String>) {
        (self.receiver.as_deref_mut(), &mut self.names)
    }
}
