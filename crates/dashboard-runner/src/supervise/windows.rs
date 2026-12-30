//! [Windows Jobs](https://learn.microsoft.com/windows/win32/procthread/job-objects) retain descendants
//! even after the initial child exits. Killing on last handle close is the unwind backstop.
mod launch;

use core::ptr::{null, null_mut};
use std::fs::File;
use std::io::{self, PipeReader, PipeWriter, Read as _};
use std::os::windows::io::{AsHandle as _, AsRawHandle as _, FromRawHandle as _, OwnedHandle};
use std::os::windows::process::ExitStatusExt as _;
use std::process::{Command, ExitStatus};
use std::thread::sleep;
use std::time::Instant;

use windows_sys::Win32::Foundation::{ERROR_BROKEN_PIPE, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows_sys::Win32::System::JobObjects::{
    CreateJobObjectW,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectBasicAccountingInformation,
    JobObjectExtendedLimitInformation,
    QueryInformationJobObject,
    SetInformationJobObject,
    TerminateJobObject,
};
use windows_sys::Win32::System::Pipes::PeekNamedPipe;
use windows_sys::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};

use super::{CLEANUP_LIMIT, TICK};

/// Null stdin without an inherited terminal or parent pipe.
pub(super) const NULL_DEVICE: &str = "NUL";

/// Non-inheritable Job and direct process handles, independent of PID recycling.
pub(super) struct ChildTree {
    /// Last close terminates all associated processes if explicit cleanup failed.
    job: OwnedHandle,
    /// Retained for unambiguous exit status, even if the child uses exit code 259.
    root: OwnedHandle,
}

/// Return a non-inheritable anonymous Job configured before the child can run.
/// See [`deadline_after_root_exit`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-runner/src/tests.rs).
///
/// # Errors
/// Return the system error or unrepresentable structure size. Drop any acquired handle.
fn new_job() -> io::Result<OwnedHandle> {
    // SAFETY: null requests default non-inheritable security and an unnamed Job.
    let handle = unsafe { CreateJobObjectW(null(), null()) };
    if handle.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: CreateJobObjectW returned a fresh non-null Job handle, valid for one CloseHandle.
    let job = unsafe { OwnedHandle::from_raw_handle(handle) };
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    let size = u32::try_from(size_of_val(&limits)).map_err(io::Error::other)?;
    // SAFETY: the live Job and initialized limits of matching class and size outlive this synchronous call.
    if unsafe {
        SetInformationJobObject(
            handle,
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size,
        )
    } == 0_i32
    {
        return Err(io::Error::last_os_error());
    }
    Ok(job)
}

impl ChildTree {
    /// Return `command` already assigned to a hidden Job, with only `input`, `output` and `diagnostic` inherited.
    /// See [`both_streams_at_their_exact_caps`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-runner/src/tests.rs).
    ///
    /// # Errors
    /// Return any Job, handle, command or process creation failure. Drop all local pipe writers even on failure.
    pub(super) fn spawn(
        command: &Command,
        input: File,
        output: PipeWriter,
        diagnostic: PipeWriter,
    ) -> io::Result<Self> {
        let job = new_job()?;
        let root = launch::create(
            command,
            job.as_handle(),
            [input.as_handle(), output.as_handle(), diagnostic.as_handle()],
        )?;
        drop((input, output, diagnostic));
        Ok(Self { job, root })
    }

    /// Return whether the direct child has signalled completion, independent of pipe EOF and Job membership.
    /// See [`both_streams_at_their_exact_caps`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-runner/src/tests.rs).
    ///
    /// # Errors
    /// Return the system wait failure without mistaking it for a live process.
    pub(super) fn exited(&self) -> io::Result<bool> {
        // SAFETY: this borrowed process handle stays open for a zero-duration poll.
        match unsafe { WaitForSingleObject(self.root.as_raw_handle(), 0) } {
            WAIT_OBJECT_0 => Ok(true),
            WAIT_TIMEOUT => Ok(false),
            _ => Err(io::Error::last_os_error()),
        }
    }

    /// Return the number of active processes in the dedicated Job, including descendants.
    /// See [`cancellation_stops_descendant`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-runner/src/tests.rs).
    ///
    /// # Errors
    /// Return an invalid structure size or a failed accounting query.
    fn active(&self) -> io::Result<u32> {
        let mut info = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
        let size = u32::try_from(size_of_val(&info)).map_err(io::Error::other)?;
        // SAFETY: the borrowed Job and exclusive aligned output match the requested class and size.
        // QueryInformationJobObject permits omitting the returned byte count.
        if unsafe {
            QueryInformationJobObject(
                self.job.as_raw_handle(),
                JobObjectBasicAccountingInformation,
                (&raw mut info).cast(),
                size,
                null_mut(),
            )
        } == 0_i32
        {
            return Err(io::Error::last_os_error());
        }
        Ok(info.ActiveProcesses)
    }

    /// Terminate remaining processes and return the root status after both exit and zero active Job members.
    /// See [`deadline_after_root_exit`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-runner/src/tests.rs).
    ///
    /// # Errors
    /// Return any termination, accounting, status or five-second cleanup deadline failure.
    pub(super) fn finish(self) -> io::Result<ExitStatus> {
        // SAFETY: the owned Job is live and private. Exit code 1 applies only to remaining processes.
        if unsafe { TerminateJobObject(self.job.as_raw_handle(), 1) } == 0_i32 {
            return Err(io::Error::last_os_error());
        }
        let started = Instant::now();
        while self.active()? != 0 || !self.exited()? {
            if started.elapsed() >= CLEANUP_LIMIT {
                return Err(io::Error::new(io::ErrorKind::TimedOut, "Job failed to stop"));
            }
            sleep(TICK);
        }
        let mut code = 0;
        // SAFETY: the signalled process is held open during this synchronous write to a DWORD.
        if unsafe { GetExitCodeProcess(self.root.as_raw_handle(), &raw mut code) } == 0_i32 {
            return Err(io::Error::last_os_error());
        }
        Ok(ExitStatus::from_raw(code))
    }
}

/// Read at most one available chunk into `buffer` from the exclusive `reader`. Return `None` when idle, zero at EOF.
/// See [`both_streams_at_their_exact_caps`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-runner/src/tests.rs).
///
/// # Errors
/// Return failed [pipe observations](https://learn.microsoft.com/windows/win32/api/namedpipeapi/nf-namedpipeapi-peeknamedpipe)
/// or a failed read without blocking on the other channel.
pub(super) fn read_available(
    reader: &mut PipeReader,
    buffer: &mut [u8],
) -> io::Result<Option<usize>> {
    let mut available = 0;
    // SAFETY: the sole reader is borrowed and open, no data buffer is requested, and only the aligned count is written.
    if unsafe {
        PeekNamedPipe(
            reader.as_raw_handle(),
            null_mut(),
            0,
            null_mut(),
            &raw mut available,
            null_mut(),
        )
    } == 0_i32
    {
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(ERROR_BROKEN_PIPE.cast_signed()) {
            return Ok(Some(0));
        }
        return Err(error);
    }
    if available == 0 {
        return Ok(None);
    }
    let count = usize::try_from(available).map_err(io::Error::other)?.min(buffer.len());
    let target = buffer
        .get_mut(..count)
        .ok_or_else(|| io::Error::other("invalid pipe count"))?;
    reader.read(target).map(Some)
}
