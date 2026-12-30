//! [Creation-time Job and handle lists](https://learn.microsoft.com/windows/win32/api/processthreadsapi/nf-processthreadsapi-updateprocthreadattribute)
//! require the exact standard handle values.
//!
//! Rust's Command duplicates those handles internally, so this module
//! passes the three known duplicates directly to
//! [CreateProcessW](https://learn.microsoft.com/windows/win32/api/processthreadsapi/nf-processthreadsapi-createprocessw).
use core::iter::repeat_n;
use core::ptr::{null, null_mut};
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt as _;
use std::os::windows::io::{AsRawHandle, BorrowedHandle, FromRawHandle as _, OwnedHandle};
use std::os::windows::process::ProcThreadAttributeList;
use std::path::Path;
use std::process::Command;
use std::{env, io};

use windows_sys::Win32::Foundation::{DUPLICATE_SAME_ACCESS, DuplicateHandle};
use windows_sys::Win32::System::Threading::{
    CREATE_NO_WINDOW,
    CREATE_UNICODE_ENVIRONMENT,
    CreateProcessW,
    EXTENDED_STARTUPINFO_PRESENT,
    GetCurrentProcess,
    PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
    PROC_THREAD_ATTRIBUTE_JOB_LIST,
    PROCESS_INFORMATION,
    STARTF_USESTDHANDLES,
    STARTUPINFOEXW,
    STARTUPINFOW,
};

#[cfg(test)]
mod tests;

/// Return an inheritable duplicate of `handle`, leaving the original non-inheritable.
/// See [`excludes_unrelated_inheritable_handles`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-runner/src/supervise/windows/launch/tests.rs).
///
/// # Errors
/// Return duplication failure without passing an invalid handle to the child.
pub(super) fn inheritable(handle: BorrowedHandle<'_>) -> io::Result<OwnedHandle> {
    // SAFETY: this API takes no parameters and returns a pseudo-handle that must not be closed.
    let current = unsafe { GetCurrentProcess() };
    let mut duplicate = null_mut();
    // SAFETY: both process parameters designate this process and the source stays live.
    // The aligned output is exclusive and receives a new real handle with unchanged access.
    if unsafe {
        DuplicateHandle(
            current,
            handle.as_raw_handle(),
            current,
            &raw mut duplicate,
            0,
            1,
            DUPLICATE_SAME_ACCESS,
        )
    } == 0_i32
    {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: successful DuplicateHandle supplies a distinct owned handle for exactly one CloseHandle.
    Ok(unsafe { OwnedHandle::from_raw_handle(duplicate) })
}

/// Return a terminated UTF-16 copy of `value`, refusing embedded terminators.
/// See [`command_preserves_arguments_and_environment`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-runner/src/tests.rs).
///
/// # Errors
/// An embedded NUL would truncate the executable or directory.
fn wide(value: &OsStr) -> io::Result<Vec<u16>> {
    let mut encoded: Vec<_> = value.encode_wide().collect();
    if encoded.contains(&0) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "embedded NUL"));
    }
    encoded.push(0);
    Ok(encoded)
}

/// Return the executable path for `program`.
///
/// Bare names use a nonempty PATH directory, never an implicit current
/// directory. A qualified path can include spaces. See [`command_preserves_arguments_and_environment`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-runner/src/tests.rs).
///
/// # Errors
/// Return errors for an empty or malformed name, implicit shell script or absent executable.
fn executable(program: &OsStr) -> io::Result<Vec<u16>> {
    let path = Path::new(program);
    if path.file_name().is_none()
        || program.as_encoded_bytes().contains(&b'"')
        || path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("bat") || ext.eq_ignore_ascii_case("cmd"))
    {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "expected an executable"));
    }
    let file = if path.extension().is_none() {
        path.with_extension("exe")
    } else {
        path.to_owned()
    };
    if file.components().count() > 1 {
        return wide(file.as_os_str());
    }
    let directories = env::var_os("PATH").unwrap_or_default();
    let found = env::split_paths(&directories)
        .filter(|directory| !directory.as_os_str().is_empty())
        .map(|directory| directory.join(&file))
        .find(|candidate| candidate.is_file())
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "executable missing from PATH"))?;
    wide(found.as_os_str())
}

/// Append `argument` to `line` using the
/// [MSVC argument rules](https://learn.microsoft.com/cpp/c-language/parsing-c-command-line-arguments).
/// Return an error on embedded NUL. See [`command_preserves_arguments_and_environment`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-runner/src/tests.rs).
///
/// # Errors
/// An embedded NUL would truncate the argument.
fn append_argument(
    line: &mut Vec<u16>,
    argument: &OsStr,
) -> io::Result<()> {
    let quote = u16::from(b'"');
    let slash = u16::from(b'\\');
    let quoted = argument.is_empty()
        || argument
            .as_encoded_bytes()
            .iter()
            .any(|byte| matches!(*byte, b' ' | b'\t'));
    if quoted {
        line.push(quote);
    }
    let mut preceding = 0_usize;
    for unit in argument.encode_wide() {
        if unit == 0 {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "embedded NUL in argument"));
        }
        if unit == quote {
            line.extend(repeat_n(slash, preceding.saturating_add(1)));
        }
        line.push(unit);
        preceding = if unit == slash { preceding.saturating_add(1) } else { 0 };
    }
    if quoted {
        line.extend(repeat_n(slash, preceding));
        line.push(quote);
    }
    Ok(())
}

/// Return mutable, terminated argv for `command`. Refuse truncation at the Windows command line limit.
/// See [`command_preserves_arguments_and_environment`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-runner/src/tests.rs).
///
/// # Errors
/// Reject embedded NUL or a command exceeding 32,767 UTF-16 units including the terminator.
fn arguments(command: &Command) -> io::Result<Vec<u16>> {
    let mut line = Vec::new();
    append_argument(&mut line, command.get_program())?;
    for argument in command.get_args() {
        line.push(u16::from(b' '));
        append_argument(&mut line, argument)?;
    }
    line.push(0);
    if line.len() > 0x7FFF {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "command line too long"));
    }
    Ok(line)
}

/// Return the sorted, double-NUL-terminated environment resolved by `command`, including clear and remove edits.
/// See [`command_preserves_arguments_and_environment`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-runner/src/tests.rs).
///
/// # Errors
/// Reject malformed variable names or embedded terminators before creating a process.
fn environment(command: &Command) -> io::Result<Vec<u16>> {
    // cmd.exe tracks per-drive working directories using inherited names such as "=D:".
    // Only the OS may supply such names. Reject all explicit name edits with a separator.
    if command
        .get_envs()
        .any(|(name, _)| name.is_empty() || name.as_encoded_bytes().contains(&b'='))
    {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid environment name"));
    }
    let mut block = Vec::new();
    for (name, value) in command.get_resolved_envs() {
        block.extend(name.encode_wide());
        block.push(u16::from(b'='));
        block.extend(value.encode_wide());
        if name.as_encoded_bytes().contains(&0) || value.as_encoded_bytes().contains(&0) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "embedded NUL in environment",
            ));
        }
        block.push(0);
    }
    if block.is_empty() {
        block.push(0);
    }
    block.push(0);
    Ok(block)
}

/// Return a process handle for `command`, assigning `job` and restricting inheritance to duplicates of `streams`.
/// See [`excludes_unrelated_inheritable_handles`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-runner/src/supervise/windows/launch/tests.rs).
///
/// # Errors
/// Return command encoding, handle duplication, attribute or process launch errors. Drop parent copies in all cases.
pub(super) fn create(
    command: &Command,
    job: BorrowedHandle<'_>,
    streams: [BorrowedHandle<'_>; 3],
) -> io::Result<OwnedHandle> {
    let program = executable(command.get_program())?;
    let mut line = arguments(command)?;
    let cwd = command
        .get_current_dir()
        .map(|directory| wide(directory.as_os_str()))
        .transpose()?;
    let block = environment(command)?;
    let [input, output, diagnostic] = streams;
    let handles = [inheritable(input)?, inheritable(output)?, inheritable(diagnostic)?];
    let inherited = handles.each_ref().map(AsRawHandle::as_raw_handle);
    let [stdin, stdout, stderr] = inherited;
    let jobs = [job.as_raw_handle()];
    let attributes = ProcThreadAttributeList::build()
        .attribute(
            usize::try_from(PROC_THREAD_ATTRIBUTE_JOB_LIST).map_err(io::Error::other)?,
            &jobs,
        )
        .attribute(
            usize::try_from(PROC_THREAD_ATTRIBUTE_HANDLE_LIST).map_err(io::Error::other)?,
            &inherited,
        )
        .finish()?;
    let startup = STARTUPINFOEXW {
        StartupInfo: STARTUPINFOW {
            cb: u32::try_from(size_of::<STARTUPINFOEXW>()).map_err(io::Error::other)?,
            dwFlags: STARTF_USESTDHANDLES,
            hStdInput: stdin,
            hStdOutput: stdout,
            hStdError: stderr,
            ..STARTUPINFOW::default()
        },
        lpAttributeList: attributes.as_ptr().cast_mut().cast(),
    };
    let mut info = PROCESS_INFORMATION::default();
    // SAFETY: all inputs, attribute arrays and referenced handles live through this synchronous call.
    // The C-layout startup structure is passed by its first field with its full size and extended flag.
    // The executable and optional cwd are terminated, the argv buffer is writable, and the Unicode block
    // ends in two NULs. Only the three real inheritable stream handles are on HANDLE_LIST.
    if unsafe {
        CreateProcessW(
            program.as_ptr(),
            line.as_mut_ptr(),
            null(),
            null(),
            1,
            CREATE_NO_WINDOW | EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT,
            block.as_ptr().cast(),
            cwd.as_ref().map_or(null(), Vec::as_ptr),
            &raw const startup.StartupInfo,
            &raw mut info,
        )
    } == 0_i32
    {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: success initializes a fresh, owned primary-thread handle. The runner needs only the process.
    drop(unsafe { OwnedHandle::from_raw_handle(info.hThread) });
    // SAFETY: the distinct non-null process handle is now owned exclusively by the caller.
    Ok(unsafe { OwnedHandle::from_raw_handle(info.hProcess) })
}
