//! Bounded benchmark admission and arithmetic. No guessed zero-cost samples.
//!
//! # Examples
//!
//! ```rust
//! use dashboard_core::microbench::{Budget, Error, OPERATIONS};
//! let mut budget = Budget::new(0);
//! assert_eq!(budget.admit(0, OPERATIONS), Ok(()), "one full suite");
//! assert_eq!(budget.finish(10), Ok(()), "within deadline");
//! assert_eq!(
//!     budget.admit(11, 1),
//!     Err(Error::Budget),
//!     "no spare operations"
//! );
//! ```
pub mod workload;
/// Maximum elapsed suite duration in microseconds, including setup between operations.
pub const SUITE_US: u64 = 1_000_000;
/// Timed repetitions per production kernel.
pub const ITERATIONS: u32 = 8;
/// Maximum admitted operations across the four-kernel suite.
pub const OPERATIONS: u32 = 4 * ITERATIONS;

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Stable benchmark rejection codes; failure never substitutes a zero-cost observation.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::microbench::{Budget, Error};
/// let mut budget = Budget::new(100);
/// assert_eq!(budget.admit(99, 1), Err(Error::Clock), "regressed clock");
/// assert_eq!(
///     budget.admit(100, 1),
///     Err(Error::Budget),
///     "permanently closed"
/// );
/// ```
pub enum Error {
    /// Nonpositive, regressed or excessive enclosing wall interval.
    Clock = 1,
    /// CPU frequency unavailable or outside the supported `1..=300MHz` bound.
    Frequency = 2,
    /// DWT cycle counter inaccessible/disabled/prohibited or no cycle progress observed.
    CounterUnavailable = 3,
    /// Cycle delta exceeds the enclosing wall/frequency bound plus timer granularity.
    CounterRange = 4,
    /// Timer not independently running at 1MHz or configuration changed during measurement.
    Timebase = 5,
    /// Original timer debug-pause word could not be verified restored.
    Restore = 6,
    /// Suite time/operation bound or admit/finish state contract was violated.
    Budget = 7,
    /// Target adapter could not establish the required exclusive benchmark context.
    Context = 8,
    /// Target watchdog policy refused the benchmark operation.
    Watchdog = 9,
    /// Workload result was missing, rejected or differed from its expected checksum.
    Checksum = 10,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// DWT observation paired with an enclosing independent monotonic wall-clock sample.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::microbench::Counter;
/// let start = Counter {
///     wall_us: 10,
///     cycles: u32::MAX,
///     control: 1,
///     demcr: 1 << 24_u32,
/// };
/// assert!(start.available(), "cycle counter enabled");
/// let blocked = Counter {
///     control: 1 | (1 << 23_u32),
///     ..start
/// };
/// assert!(!blocked.available(), "cycle counting prohibited");
/// ```
pub struct Counter {
    /// Boot-relative timer microseconds, sampled outside the associated DWT read.
    pub wall_us: u64,
    /// Raw wrapping 32-bit DWT CYCCNT value.
    pub cycles: u32,
    /// Raw DWT CTRL: CYCCNTENA must be set and NOCYCCNT/CYCDISS clear.
    pub control: u32,
    /// Raw DEMCR; TRCENA bit24 must permit trace counters.
    pub demcr: u32,
}
impl Counter {
    /// Returns whether CTRL/DEMCR enable and permit CYCCNT. Does not itself prove
    /// counter progress; see the [Arm DWT register model](https://arm-software.github.io/CMSIS_6/v6.0.0/Core/structDWT__Type.html).
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::microbench::Counter;
    /// let start = Counter {
    ///     wall_us: 10,
    ///     cycles: u32::MAX,
    ///     control: 1,
    ///     demcr: 1 << 24_u32,
    /// };
    /// assert!(Counter::available(start), "trace enabled");
    /// assert!(
    ///     !Counter::available(Counter { demcr: 0, ..start }),
    ///     "no trace enable"
    /// );
    /// ```
    #[must_use = "check DWT eligibility before admitting a sample"]
    #[inline]
    pub const fn available(self) -> bool {
        self.control & ((1 << 25) | (1 << 23) | 1) == 1 && self.demcr & (1 << 24) != 0
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Admitted cycle delta within a positive, independently bounded wall-clock interval.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::microbench::{Counter, Measurement};
/// let start = Counter {
///     wall_us: 10,
///     cycles: u32::MAX,
///     control: 1,
///     demcr: 1 << 24_u32,
/// };
/// let end = Counter {
///     wall_us: 11,
///     cycles: 1,
///     ..start
/// };
/// assert_eq!(
///     Measurement::check(start, end, 1_000_000),
///     Ok(Measurement {
///         start_us: 10,
///         end_us: 11,
///         cycles: 2
///     }),
///     "one raw wrap"
/// );
/// ```
pub struct Measurement {
    /// Start of enclosing timer interval in microseconds.
    pub start_us: u64,
    /// End of enclosing timer interval in microseconds, strictly after start.
    pub end_us: u64,
    /// Positive wrapping CYCCNT difference proven within the supported wall/frequency bound.
    pub cycles: u32,
}
impl Measurement {
    /// Returns a measurement between `start` and `end` at actual `cpu_hz` in
    /// `1..=300_000_000`. Requires enabled counters, wall duration `1..=SUITE_US`
    /// and positive cycles no greater than ceil((wall+1us)*frequency). Returns
    /// Frequency/CounterUnavailable/Clock/CounterRange without mutating observations.
    /// Caller must establish a non-pausing independent timer and enclosing read order;
    /// those assumptions plus the bounds exclude multiple counter wraps.
    ///
    /// # Errors
    ///
    /// Rejects unavailable frequencies or counters, invalid wall intervals and implausible cycle deltas.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::microbench::{Counter, Error, Measurement};
    /// let start = Counter {
    ///     wall_us: 10,
    ///     cycles: u32::MAX,
    ///     control: 1,
    ///     demcr: 1 << 24_u32,
    /// };
    /// let end = Counter {
    ///     wall_us: 11,
    ///     cycles: 1,
    ///     ..start
    /// };
    /// assert_eq!(
    ///     Measurement::check(start, end, 1_000_000).map(|sample| sample.cycles),
    ///     Ok(2),
    ///     "inclusive one-tick allowance"
    /// );
    /// assert_eq!(
    ///     Measurement::check(start, Counter { cycles: 2, ..end }, 1_000_000),
    ///     Err(Error::CounterRange),
    ///     "too many cycles"
    /// );
    /// ```
    #[inline]
    pub fn check(
        start: Counter,
        end: Counter,
        cpu_hz: u32,
    ) -> Result<Self, Error> {
        if cpu_hz == 0 || cpu_hz > 300_000_000 {
            return Err(Error::Frequency);
        }
        if !start.available() || !end.available() {
            return Err(Error::CounterUnavailable);
        }
        let wall = end.wall_us.checked_sub(start.wall_us).ok_or(Error::Clock)?;
        if wall == 0 || wall > SUITE_US {
            return Err(Error::Clock);
        }
        let cycles = end.cycles.wrapping_sub(start.cycles);
        if cycles == 0 {
            return Err(Error::CounterUnavailable);
        }
        // The outer wall sample encloses both counter reads. One microsecond
        // tolerance covers timer granularity; the <=300MHz/1s bound excludes
        // multiple wraps when the checked, non-pausing timer keeps running.
        // The checked product is at most 1_000_001 * 300_000_000, well inside u64.
        let maximum = wall.strict_add(1).strict_mul(u64::from(cpu_hz)).div_ceil(1_000_000);
        if u64::from(cycles) > maximum {
            return Err(Error::CounterRange);
        }
        Ok(Self {
            start_us: start.wall_us,
            end_us: end.wall_us,
            cycles,
        })
    }
}

/// Clock driving the benchmark timer. Only the independent tick can bound cycle counts.
///
/// # Examples
///
/// A system-clock timer fails admission even when the independent tick is running.
///
/// ```rust
/// use dashboard_core::microbench::{Error, Timebase, TimerSource, with_running_timer};
/// let mut timer = Timebase {
///     paused: false,
///     source: TimerSource::System,
///     tick_enabled: true,
///     tick_running: true,
///     tick_cycles: 12,
///     reference_hz: 12_000_000,
///     debug_pause: 7,
/// };
/// assert_eq!(
///     with_running_timer(&mut timer, |snapshot| Ok(snapshot.debug_pause)),
///     Err(Error::Timebase),
///     "system clock cannot serve as an independent reference"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimerSource {
    /// Dedicated tick generator, subject to frequency and run-state checks.
    Tick,
    /// System clock, ineligible for independent timing.
    System,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Hardware timer admission snapshot; debug pause is modified/restored separately.
///
/// # Examples
///
/// Replay a misconfigured clock locally. No counter is sampled.
///
/// ```rust
/// use dashboard_core::microbench::{Error, Timebase, TimerSource, with_running_timer};
/// let mut timer = Timebase {
///     paused: false,
///     source: TimerSource::Tick,
///     tick_enabled: true,
///     tick_running: true,
///     tick_cycles: 12,
///     reference_hz: 12_000_000,
///     debug_pause: 7,
/// };
/// timer.tick_cycles = 13;
/// assert_eq!(
///     with_running_timer(&mut timer, |snapshot| Ok(snapshot.debug_pause)),
///     Err(Error::Timebase),
///     "not a one MHz tick"
/// );
/// ```
pub struct Timebase {
    /// Timer pause status; must be false.
    pub paused: bool,
    /// Selected timer clock, independent of whether the tick generator is enabled.
    pub source: TimerSource,
    /// Independent tick generator is enabled.
    pub tick_enabled: bool,
    /// Tick generator reports running.
    pub tick_running: bool,
    /// Reference clock cycles per timer tick, exactly `reference_hz / 1_000_000`.
    pub tick_cycles: u32,
    /// Actual reference frequency in Hz, at least 1MHz and an exact MHz multiple.
    pub reference_hz: u32,
    /// Raw timer DBGPAUSE register, including unrelated bits preserved by the wrapper.
    pub debug_pause: u32,
}
impl Timebase {
    /// Returns whether this snapshot describes an unpaused independently sourced 1MHz timer.
    ///
    /// An oversized tick divisor cannot pass by overflowing the frequency calculation.
    /// See [`timer_replay_preserves_failure_and_pause_word`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/microbench.rs).
    const fn valid(self) -> bool {
        !self.paused
            && matches!(self.source, TimerSource::Tick)
            && self.tick_enabled
            && self.tick_running
            && self.reference_hz >= 1_000_000
            && matches!(self.tick_cycles.checked_mul(1_000_000),Some(frequency) if frequency==self.reference_hz)
    }
}
/// Synchronous timer configuration adapter; caller owns exclusive register access for the wrapper duration.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::microbench::{Timebase, TimerPort, TimerSource};
/// let mut timer = Timebase {
///     paused: false,
///     source: TimerSource::Tick,
///     tick_enabled: true,
///     tick_running: true,
///     tick_cycles: 12,
///     reference_hz: 12_000_000,
///     debug_pause: 7,
/// };
/// TimerPort::write_debug_pause(&mut timer, 1);
/// assert_eq!(TimerPort::read(&timer).debug_pause, 1, "local replay only");
/// ```
pub trait TimerPort {
    /// Returns current timer/tick/reference/debug-pause evidence without modifying hardware.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::microbench::{Timebase, TimerPort, TimerSource};
    /// let timer = Timebase {
    ///     paused: false,
    ///     source: TimerSource::Tick,
    ///     tick_enabled: true,
    ///     tick_running: true,
    ///     tick_cycles: 12,
    ///     reference_hz: 12_000_000,
    ///     debug_pause: 7,
    /// };
    /// assert_eq!(
    ///     TimerPort::read(&timer).reference_hz,
    ///     12_000_000,
    ///     "recorded clock"
    /// );
    /// ```
    fn read(&self) -> Timebase;
    /// Writes raw debug-pause `value`, preserving no bits implicitly; subsequent readback verifies effect.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::microbench::{Timebase, TimerPort, TimerSource};
    /// let mut timer = Timebase {
    ///     paused: false,
    ///     source: TimerSource::Tick,
    ///     tick_enabled: true,
    ///     tick_running: true,
    ///     tick_cycles: 12,
    ///     reference_hz: 12_000_000,
    ///     debug_pause: 7,
    /// };
    /// let port: &mut dyn TimerPort = &mut timer;
    /// port.write_debug_pause(2);
    /// assert_eq!(
    ///     port.read().debug_pause,
    ///     2,
    ///     "replace the entire recorded word"
    /// );
    /// ```
    fn write_debug_pause(
        &mut self,
        value: u32,
    );
}

/// Offline replay on a caller-owned snapshot. Writes affect only this value.
///
/// This cannot sample hardware, establish real counter progress or authorize device operation.
impl TimerPort for Timebase {
    /// Returns the recorded settings, including any local pause-word edits.
    ///
    /// The callback sees only unrelated pause bits while the timer is armed.
    /// See [`timer_replay_preserves_failure_and_pause_word`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/microbench.rs).
    #[inline]
    fn read(&self) -> Timebase { *self }

    /// Replaces only the recorded debug-pause word with `value` without any register access.
    ///
    /// Even a drifted capture must restore its original pause word.
    /// See [`timer_replay_preserves_failure_and_pause_word`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/microbench.rs).
    #[inline]
    fn write_debug_pause(
        &mut self,
        value: u32,
    ) {
        self.debug_pause = value;
    }
}

/// Restore the saved debug-pause word after every normal success/error return.
///
/// On the device, a panic or hardware fault still relies on watchdog reset.
/// Validates `port`, clears its core-debug pause bits1/2, then calls `run` with
/// exclusive access only after exact readback. Returns `run`'s result unless timer
/// configuration drift produces Timebase or final pause-word restoration produces
/// Restore (which takes precedence). Invalid initial timebase performs no writes.
///
/// # Errors
///
/// Invalid setup or drift returns `Timebase`. Restore failure takes priority over all errors from `run`.
///
/// # Examples
///
/// Use a recorded snapshot to exercise the wrapper without writing any hardware.
///
/// ```rust
/// use dashboard_core::microbench::{Error, Timebase, TimerSource, with_running_timer};
/// let mut timer = Timebase {
///     paused: false,
///     source: TimerSource::Tick,
///     tick_enabled: true,
///     tick_running: true,
///     tick_cycles: 12,
///     reference_hz: 12_000_000,
///     debug_pause: 7,
/// };
/// assert_eq!(
///     with_running_timer(&mut timer, |snapshot| Ok(snapshot.debug_pause)),
///     Ok(1),
///     "clear just bits one and two"
/// );
/// assert_eq!(timer.debug_pause, 7, "restored after success");
/// let result =
///     with_running_timer::<Timebase, (), _>(&mut timer, |_snapshot| Err(Error::Watchdog));
/// assert_eq!(result, Err(Error::Watchdog), "preserve the rejection");
/// assert_eq!(timer.debug_pause, 7, "restored after failure");
/// ```
#[inline]
pub fn with_running_timer<P, R, Run>(
    port: &mut P,
    run: Run,
) -> Result<R, Error>
where
    P: TimerPort,
    Run: FnOnce(&mut P) -> Result<R, Error>,
{
    let saved = port.read();
    if !saved.valid() {
        return Err(Error::Timebase);
    }
    let expected = Timebase {
        debug_pause: saved.debug_pause & !6,
        ..saved
    };
    port.write_debug_pause(expected.debug_pause);
    let mut result = if port.read() == expected {
        run(port)
    } else {
        Err(Error::Timebase)
    };
    if port.read() != expected {
        result = Err(Error::Timebase);
    }
    port.write_debug_pause(saved.debug_pause);
    if port.read().debug_pause != saved.debug_pause {
        return Err(Error::Restore);
    }
    result
}

/// Fail-closed suite admission: at most 32 operations within one second, one active batch at a time.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::microbench::{Budget, Error};
/// let mut budget = Budget::new(0);
/// assert_eq!(budget.admit(0, 8), Ok(()), "first batch");
/// assert_eq!(budget.admit(1, 8), Err(Error::Budget), "overlap denied");
/// ```
#[derive(Debug)]
pub struct Budget {
    /// Suite origin in monotonic microseconds.
    origin: u64,
    /// Last accepted admission/completion time in microseconds.
    last: u64,
    /// Cumulative admitted operations, including an unfinished batch.
    operations: u32,
    /// One admitted batch still awaits its finish observation.
    active: bool,
    /// Any previous budget/clock error permanently closed admission.
    closed: bool,
}
impl Budget {
    /// Returns an open, idle suite with microsecond origin `now_us` and zero operations.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::microbench::Budget;
    /// let mut budget = Budget::new(u64::MAX);
    /// assert_eq!(budget.admit(u64::MAX, 1), Ok(()), "no elapsed time");
    /// ```
    #[must_use = "keep the budget across all four batches"]
    #[inline]
    pub const fn new(now_us: u64) -> Self {
        Self {
            origin: now_us,
            last: now_us,
            operations: 0,
            active: false,
            closed: false,
        }
    }

    /// Reserves positive `operations` at monotonic `now_us` microseconds. Returns
    /// success only while idle/open, before the one-second deadline and within 32
    /// total operations. Any failure permanently closes the suite; success advances
    /// its clock/count and marks the batch active without refunding on later failure.
    ///
    /// # Errors
    ///
    /// A regressed clock or invalid batch closes admission permanently. No failed batch may be retried.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::microbench::{Budget, Error, SUITE_US};
    /// let mut budget = Budget::new(0);
    /// assert_eq!(
    ///     budget.admit(SUITE_US, 1),
    ///     Err(Error::Budget),
    ///     "cannot begin at deadline"
    /// );
    /// ```
    #[inline]
    pub fn admit(
        &mut self,
        now_us: u64,
        operations: u32,
    ) -> Result<(), Error> {
        let result = (|| {
            if self.closed || self.active || operations == 0 {
                return Err(Error::Budget);
            }
            if now_us < self.last {
                return Err(Error::Clock);
            }
            // The clock never falls below origin and successful admissions never exceed OPERATIONS.
            if now_us.strict_sub(self.origin) >= SUITE_US || operations > OPERATIONS.strict_sub(self.operations) {
                return Err(Error::Budget);
            }
            self.operations = self.operations.strict_add(operations);
            self.active = true;
            self.last = now_us;
            Ok(())
        })();
        if result.is_err() {
            self.closed = true;
        }
        result
    }

    /// Completes the active batch at `now_us` microseconds, allowing equality with
    /// the one-second deadline. Returns Clock for regression or Budget for invalid
    /// lifecycle/late completion. Always clears active state; any error permanently
    /// closes admission, while success advances the last clock.
    ///
    /// # Errors
    ///
    /// Returns `Clock` on regression or `Budget` for a missing batch or expiry. Both close admission.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::microbench::{Budget, Error, SUITE_US};
    /// let mut budget = Budget::new(0);
    /// assert_eq!(budget.admit(0, 8), Ok(()), "first batch");
    /// assert_eq!(budget.finish(SUITE_US), Ok(()), "finish at deadline");
    /// assert_eq!(
    ///     budget.finish(SUITE_US),
    ///     Err(Error::Budget),
    ///     "duplicate completion"
    /// );
    /// ```
    #[inline]
    pub const fn finish(
        &mut self,
        now_us: u64,
    ) -> Result<(), Error> {
        let result = if self.closed || !self.active {
            Err(Error::Budget)
        } else if now_us < self.last {
            Err(Error::Clock)
        } else if now_us.strict_sub(self.origin) > SUITE_US {
            Err(Error::Budget)
        } else {
            Ok(())
        };
        self.active = false;
        if result.is_err() {
            self.closed = true;
        } else {
            self.last = now_us;
        }
        result
    }
}

/// Copying the active budget would allow the same run to spend it twice.
impl !Copy for Budget {}

#[cfg(test)]
/// Synchronous timer replay without hardware access.
mod tests {
    use super::{Error, Timebase, TimerPort as _, TimerSource, with_running_timer};
    /// Exercises invalid starts, drift, callback failure and exact debug-pause restoration.
    ///
    /// # Panics
    ///
    /// Panics if a rejected snapshot runs the callback or restoration loses unrelated bits.
    #[test]
    fn timer_replay_preserves_failure_and_pause_word() {
        let mut timer = Timebase {
            paused: false,
            source: TimerSource::Tick,
            tick_enabled: true,
            tick_running: true,
            tick_cycles: u32::MAX,
            reference_hz: 12_000_000,
            debug_pause: 0x8000_0007,
        };
        let mut calls = 0_u8;
        assert_eq!(
            with_running_timer(&mut timer, |_| {
                calls = calls.strict_add(1);
                Ok(())
            }),
            Err(Error::Timebase)
        );
        assert_eq!(calls, 0);
        assert_eq!(timer.debug_pause, 0x8000_0007);
        timer.tick_cycles = 12;
        let result = with_running_timer::<Timebase, (), _>(&mut timer, |snapshot| {
            calls = calls.strict_add(1);
            assert_eq!(snapshot.read().debug_pause, 0x8000_0001);
            Err(Error::Watchdog)
        });
        assert_eq!(result, Err(Error::Watchdog));
        assert_eq!(timer.read().debug_pause, 0x8000_0007);
        let drift = with_running_timer::<Timebase, (), _>(&mut timer, |snapshot| {
            calls = calls.strict_add(1);
            snapshot.tick_running = false;
            Err(Error::Clock)
        });
        assert_eq!(drift, Err(Error::Timebase));
        assert_eq!(calls, 2);
        assert_eq!(timer.read().debug_pause, 0x8000_0007);
        assert!(!timer.tick_running);
    }
}
