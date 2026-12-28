//! OS and architecture admission for the Windows helper.
use std::env::consts::ARCH;

#[cfg(windows)]
/// Return the Windows build and architecture check plus observation text.
///
/// Require a successful query, major version 10, build 10240 or later and
/// reported AMD64 with an x86-64 helper. This is a prerequisite observation
/// only. Emulation can affect the [reported architecture](https://learn.microsoft.com/en-us/windows/win32/api/sysinfoapi/nf-sysinfoapi-getnativesysteminfo).
///
/// An admitted host report identifies a Windows 10 kernel and AMD64. See
/// [`host_report_identifies_the_running_helper`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/host.rs).
pub(super) fn host() -> (bool, String) {
    use windows_sys::Wdk::System::SystemServices::RtlGetVersion;
    use windows_sys::Win32::System::SystemInformation::{
        GetNativeSystemInfo,
        OSVERSIONINFOW,
        PROCESSOR_ARCHITECTURE_AMD64,
        SYSTEM_INFO,
    };

    let Ok(bytes) = u32::try_from(size_of::<OSVERSIONINFOW>()) else {
        return (false, "Windows version structure too large".to_owned());
    };
    let mut version = OSVERSIONINFOW {
        dwOSVersionInfoSize: bytes,
        ..OSVERSIONINFOW::default()
    };
    // SAFETY: the initialized, aligned output has the exact byte size indicated
    // to RtlGetVersion and remains exclusively borrowed through the call.
    let status = unsafe { RtlGetVersion(&raw mut version) };
    let mut system = SYSTEM_INFO::default();
    // SAFETY: the writable SYSTEM_INFO lives through this synchronous call.
    unsafe {
        GetNativeSystemInfo(&raw mut system);
    }
    // SAFETY: SYSTEM_INFO exposes wProcessorArchitecture in the documented
    // two-WORD view of its first DWORD. Both fields admit every bit pattern.
    let arch = unsafe { system.Anonymous.Anonymous.wProcessorArchitecture };
    (
        status == 0
            && version.dwMajorVersion == 10
            && version.dwBuildNumber >= 10240
            && arch == PROCESSOR_ARCHITECTURE_AMD64
            && cfg!(target_arch = "x86_64"),
        format!(
            "Windows {}.{} build {}, native architecture {}, helper {ARCH}",
            version.dwMajorVersion, version.dwMinorVersion, version.dwBuildNumber, arch,
        ),
    )
}
#[cfg(not(windows))]
/// Return unsupported and the build's OS and architecture names without probing a device.
///
/// The report ends with the helper architecture in
/// [`host_report_identifies_the_running_helper`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/host.rs).
pub(super) fn host() -> (bool, String) {
    use std::env::consts::OS;
    (false, format!("{OS} {ARCH}"))
}

#[cfg(test)]
mod tests {
    //! Check the host report without inspecting USB devices or running tools.
    use std::env::consts::ARCH;

    use super::host;
    use crate::fixture_checks::check;

    /// Return success if a supported report identifies both native AMD64 and an x86-64 helper.
    ///
    /// # Errors
    /// Report a missing architecture, unsupported admission or inconsistent OS prefix.
    #[test]
    fn host_report_identifies_the_running_helper() -> Result<(), String> {
        let (supported, report) = host();
        check!(report.ends_with(ARCH));
        if !cfg!(windows) {
            check!(!supported);
        }
        if supported {
            check!(cfg!(all(windows, target_arch = "x86_64")));
            check!(report.starts_with("Windows 10."));
            check!(report.ends_with("native architecture 9, helper x86_64"));
        }
        Ok(())
    }
}
