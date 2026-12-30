//! Each launch starts a [new session](https://man7.org/linux/man-pages/man2/setsid.2.html).
//! [WNOWAIT](https://man7.org/linux/man-pages/man2/waitpid.2.html) pins the group leader's ID through
//! the final [group signal](https://man7.org/linux/man-pages/man2/kill.2.html).
use core::sync::atomic::{AtomicBool, Ordering};
use core::time::Duration;
use std::fs::File;
use std::io::{self, PipeReader, PipeWriter, Read as _};
use std::os::fd::AsFd as _;
use std::os::unix::process::CommandExt as _;
use std::process::{Child, Command, ExitStatus};
use std::thread::sleep;
use std::time::Instant;

use nix::errno::Errno;
use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
use nix::sys::signal::{Signal, killpg};
use nix::sys::wait::{Id, WaitPidFlag, WaitStatus, waitid};
use nix::unistd::Pid;

use super::{CLEANUP_LIMIT, TICK};

/// Null stdin without an inherited terminal or parent pipe.
pub(super) const NULL_DEVICE: &str = "/dev/null";

/// Failed best-effort cleanup while unwinding must prevent later launches.
static CLEANUP_FAILED: AtomicBool = AtomicBool::new(false);

/// A direct child whose PID also identifies the isolated process group until it is reaped.
pub(super) struct ChildTree {
    /// Live or waitable child. Only this object may reap the group leader.
    child: Child,
    /// True once cleanup has been attempted, including a failed reap.
    finished: bool,
}

impl ChildTree {
    /// Return `command` running in a fresh session with `input`, `output` and `diagnostic` as its standard handles.
    /// See [`both_streams_at_their_exact_caps`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-runner/src/tests.rs).
    ///
    /// # Errors
    /// Return any previous unwind failure or spawn error. Release parent copies of the pipes on either path.
    pub(super) fn spawn(
        command: &mut Command,
        input: File,
        output: PipeWriter,
        diagnostic: PipeWriter,
    ) -> io::Result<Self> {
        if CLEANUP_FAILED.load(Ordering::Acquire) {
            return Err(io::Error::other("previous child cleanup failed during unwind"));
        }
        // Use the original Command. Its Unix representation tracks invalid NULs outside get_args().
        let child = command
            .setsid(true)
            .stdin(input)
            .stdout(output)
            .stderr(diagnostic)
            .spawn()?;
        Ok(Self { child, finished: false })
    }

    /// Return the positive session leader PID before reaping. Reject invalid or reserved group numbers.
    /// See [`deadline_after_root_exit`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-runner/src/tests.rs).
    ///
    /// # Errors
    /// Return an error if the child lacks a unique valid PID.
    fn group(&self) -> io::Result<Pid> {
        let pid = i32::try_from(self.child.id()).map_err(io::Error::other)?;
        if pid <= 1_i32 {
            return Err(io::Error::other("invalid child process group"));
        }
        Ok(Pid::from_raw(pid))
    }

    /// Return true only if the direct child has exited. Retain the zombie until the last group signal.
    /// See [`deadline_after_root_exit`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-runner/src/tests.rs).
    ///
    /// # Errors
    /// A wait failure other than interruption prevents further assumptions about PID ownership.
    pub(super) fn exited(&self) -> io::Result<bool> {
        let flags = WaitPidFlag::WNOHANG | WaitPidFlag::WEXITED | WaitPidFlag::WNOWAIT;
        match waitid(Id::Pid(self.group()?), flags) {
            Ok(status) => Ok(matches!(status, WaitStatus::Exited(..) | WaitStatus::Signaled(..))),
            Err(error) => {
                if error == Errno::EINTR {
                    Ok(false)
                } else {
                    Err(error.into())
                }
            }
        }
    }

    /// Signal the still-owned group with `signal`. Return success for an already empty group.
    /// See [`cancellation_stops_descendant`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-runner/src/tests.rs).
    ///
    /// # Errors
    /// Return an invalid group number or signal delivery failure.
    fn signal(
        &self,
        signal: Signal,
    ) -> io::Result<()> {
        if let Err(error) = killpg(self.group()?, signal)
            && error != Errno::ESRCH
        {
            return Err(error.into());
        }
        Ok(())
    }

    /// Stop the group before reaping its leader, allowing a running tool 200 ms to handle termination.
    /// Return the original direct-child status when already exited. See [`deadline_after_root_exit`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-runner/src/tests.rs).
    ///
    /// # Errors
    /// Return a signal delivery failure, wait failure or cleanup timeout. Never signal a reaped leader.
    fn stop(&mut self) -> io::Result<ExitStatus> {
        let started = Instant::now();
        let graceful = if self.exited()? {
            Ok(())
        } else {
            let sent = self.signal(Signal::SIGTERM);
            sleep(Duration::from_millis(200));
            sent
        };
        let forced = self.signal(Signal::SIGKILL);
        loop {
            if let Some(status) = self.child.try_wait()? {
                graceful?;
                forced?;
                return Ok(status);
            }
            if started.elapsed() >= CLEANUP_LIMIT {
                return Err(io::Error::new(io::ErrorKind::TimedOut, "child failed to stop"));
            }
            sleep(TICK);
        }
    }

    /// Return the final direct-child status or a fatal cleanup failure. Disarm the backstop on either outcome.
    /// See [`quota_delivers_prefix_before_failure`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-runner/src/tests.rs).
    ///
    /// # Errors
    /// Propagate signal, wait and deadline failures.
    pub(super) fn finish(mut self) -> io::Result<ExitStatus> {
        self.finished = true;
        self.stop()
    }
}

impl Drop for ChildTree {
    /// On observer unwind, stop the group and latch any failed cleanup before control returns to a caller.
    /// See [`callback_failure_stops_descendant`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-runner/src/tests.rs).
    fn drop(&mut self) {
        if !self.finished && self.stop().is_err() {
            CLEANUP_FAILED.store(true, Ordering::Release);
        }
    }
}

/// Read from the exclusive `reader` into `buffer`. Return no progress on an interrupted or idle poll, zero at EOF.
/// See [`both_streams_at_their_exact_caps`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-runner/src/tests.rs).
///
/// # Errors
/// Return polling and read errors to the supervisor for tree cleanup.
pub(super) fn read_available(
    reader: &mut PipeReader,
    buffer: &mut [u8],
) -> io::Result<Option<usize>> {
    let mut descriptors = [PollFd::new(reader.as_fd(), PollFlags::POLLIN)];
    match poll(&mut descriptors, PollTimeout::ZERO) {
        Ok(0) => Ok(None),
        Ok(_) => reader.read(buffer).map(Some),
        Err(error) => {
            if error == Errno::EINTR {
                Ok(None)
            } else {
                Err(error.into())
            }
        }
    }
}
