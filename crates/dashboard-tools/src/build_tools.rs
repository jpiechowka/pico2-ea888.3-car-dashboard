//! Host build subprocesses and file-only UF2 conversion. No API selects or opens a device.
use core::iter::once;
use core::time::Duration;
use std::env;
use std::ffi::OsStr;
use std::fs::{DirBuilder, File};
use std::io::{ErrorKind, Write as _};
use std::path::{Path, PathBuf};
use std::process::Command;

use dashboard_runner::{Options, run_stream};

use crate::{bench, event, files, sha};

/// Explicit Cortex-M33 options shared by the device crates. Binary-only inlining is a separate argument.
pub(crate) const ARM_FLAGS: [&str; 10] = [
    "-Z",
    "emit-stack-sizes",
    "-C",
    "link-arg=--nmagic",
    "-C",
    "link-arg=-Tlink.x",
    "-C",
    "link-arg=-Tdefmt.x",
    "-C",
    "target-cpu=cortex-m33",
];

/// Exact Windows x64 2.3.1 binary extracted by Studio from its pinned official archive.
pub(crate) use dashboard_config_tools::PICOTOOL_SHA256 as CONVERTER_SHA256;

/// Environment families owned by the build, compared without ASCII case distinctions.
const OWNED: [&str; 11] = [
    "RUSTC",
    "RUSTFLAGS",
    "RUSTDOC",
    "CARGO_ENCODED_",
    "CARGO_BUILD_",
    "CARGO_PROFILE_",
    "CARGO_TARGET_",
    "CARGO_INCREMENTAL",
    "CARGO_FEATURE_",
    "DASHBOARD_",
    "BLE_PROBE_",
];

/// Return the unique dated toolchain from `text` in the checked-in canonical declaration format.
///
/// Duplicate quoted channel keys and malformed dates fail pin selection.
/// See [`build_tools::tests::pins`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/build_tools.rs).
///
/// # Errors
/// Reject missing, duplicate, noncanonical or otherwise ambiguous channel assignments.
fn channel(text: &str) -> Result<&str, String> {
    let mut declarations = text.lines().map(str::trim).filter(|line| {
        line.split_once('=')
            .is_some_and(|(key, _)| matches!(key.trim(), "channel" | "\"channel\"" | "'channel'"))
    });
    let selected = declarations
        .next()
        .and_then(|line| line.strip_prefix("channel = \""))
        .and_then(|value| value.strip_suffix('"'))
        .ok_or("missing canonical toolchain channel")?;
    let date = selected.strip_prefix("nightly-").ok_or("expected dated nightly")?;
    if declarations.next().is_some()
        || date.len() != 10
        || !date.bytes().enumerate().all(|(index, byte)| {
            match index {
                4 | 7 => byte == b'-',
                _ => byte.is_ascii_digit(),
            }
        })
    {
        return Err("invalid or duplicate nightly pin".into());
    }
    Ok(selected)
}

/// Return the compiled channel after checking both host and firmware pins at `repo`.
///
/// A mismatched firmware channel fails before launching a tool.
/// See [`build_tools::tests::pins`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/build_tools.rs).
///
/// # Errors
/// Reject missing, oversized or nonmatching toolchain files before launch.
pub(crate) fn toolchain(repo: &Path) -> Result<&'static str, String> {
    let pinned = channel(include_str!("../../../rust-toolchain.toml"))?;
    for path in ["rust-toolchain.toml", "firmware/rust-toolchain.toml"] {
        let bytes = files::read(&repo.join(path), 4096, "toolchain")?;
        if channel(str::from_utf8(&bytes).map_err(|error| error.to_string())?)? != pinned {
            return Err("toolchain mismatch, rebuild dashboard-tools at the checkout pin".into());
        }
    }
    Ok(pinned)
}

/// Return whether `key` identifies a compiler, output or application override that may not be inherited.
///
/// Compiler and application overrides are removed while ordinary path lookup survives.
/// See [`build_tools::tests::child_settings`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/build_tools.rs).
fn owned(key: &OsStr) -> bool {
    let upper = key.to_ascii_uppercase();
    OWNED
        .iter()
        .any(|prefix| upper.as_encoded_bytes().starts_with(prefix.as_bytes()))
}

/// Reset compiler and project overrides on `command` without changing the parent.
///
/// Run from `firmware` with `pin`, fresh `target` directory, `jobs` workers and `defmt` filter.
/// Return the configured command for adding explicit build inputs.
///
/// The configured command keeps the explicit M33 target, release settings and job limit.
/// See [`build_tools::tests::child_settings`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/build_tools.rs).
pub(crate) fn configure<'cmd>(
    command: &'cmd mut Command,
    firmware: &Path,
    pin: &str,
    target: &Path,
    jobs: u16,
    defmt: &str,
) -> &'cmd mut Command {
    for (key, _) in env::vars_os() {
        if owned(&key) {
            let _cleared = command.env_remove(key);
        }
    }
    command
        .current_dir(firmware)
        .env("RUSTUP_TOOLCHAIN", pin)
        .env("RUSTUP_AUTO_INSTALL", "0")
        .env("CARGO_ENCODED_RUSTFLAGS", ARM_FLAGS.join("\u{1F}"))
        .env("CARGO_PROFILE_RELEASE_STRIP", "none")
        .env("CARGO_TARGET_DIR", target)
        .env("CARGO_BUILD_JOBS", jobs.to_string())
        .env("CARGO_INCREMENTAL", "0")
        .env("DEFMT_LOG", defmt)
}

/// Run trusted `command` with `timeout`, appending its public arguments and bounded child bytes to `log`.
///
/// Return trimmed UTF-8 stdout. Use `tool` and `stage` only for fixed, public context.
/// Do not pass commands containing private argument values or machine payloads.
///
/// The log records two successful tool queries and a later compiler failure.
/// See [`probe::build::tests::retained_preflight_failure`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/probe/build/tests.rs).
///
/// # Errors
/// Return a logging, supervision, decoding or child status failure. Earlier bytes remain in the attempt log.
pub(crate) fn run(
    command: &mut Command,
    timeout: Duration,
    log: &mut File,
    tool: &'static str,
    stage: &'static str,
) -> Result<String, String> {
    let words = once(command.get_program())
        .chain(command.get_args())
        .map(|word| word.to_str().ok_or("non-UTF8 build command"))
        .collect::<Result<Vec<_>, _>>()?;
    let arguments = serde_json::to_string(&words).map_err(|error| error.to_string())?;
    writeln!(log, "{arguments}").map_err(|error| format!("{stage} log: {error}"))?;
    event(
        tool,
        stage,
        format_args!("start timeout_s={} command={arguments}", timeout.as_secs()),
    )?;
    let result = run_stream(
        command,
        Options {
            timeout,
            ..Options::default()
        },
        &mut |_, bytes| log.write_all(bytes),
    );
    let completed = result.map_err(|error| format!("{stage}: {error}"))?;
    writeln!(log, "\nexit={}", completed.status)
        .and_then(|()| log.sync_all())
        .map_err(|error| format!("{stage} log: {error}"))?;
    let diagnostics = str::from_utf8(&completed.stderr).map_err(|error| format!("{stage} stderr: {error}"))?;
    if !completed.status.success() {
        let start = diagnostics.ceil_char_boundary(diagnostics.len().saturating_sub(1536));
        let (_, tail) = diagnostics.split_at(start);
        return Err(format!(
            "{stage} failed ({}), inspect commands.log\n{tail}",
            completed.status
        ));
    }
    let text = str::from_utf8(&completed.stdout).map_err(|error| format!("{stage} stdout: {error}"))?;
    event(
        tool,
        stage,
        format_args!("exit=0 stdout_bytes={} stderr_bytes={}", text.len(), diagnostics.len()),
    )?;
    Ok(text.trim().to_owned())
}

/// Return the configured converter path at `repo` only if its bytes match the pinned official executable.
///
/// An existing executable with unexpected bytes is never run.
/// See [`build_tools::tests::untrusted_converter`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/build_tools.rs).
///
/// # Errors
/// Reject missing, linked, oversized, changed or unexpected files before invoking any conversion command.
fn converter(repo: &Path) -> Result<PathBuf, String> {
    let path = repo.join("target/configurator-tools/bin/picotool.exe");
    if !path.symlink_metadata().is_ok_and(|info| info.is_file()) {
        return Err("missing pinned picotool, run configurator/Studio.ps1 -Setup".into());
    }
    let bytes = files::read(&path, 16 * 1024 * 1024, "picotool")?;
    if sha(&bytes) != CONVERTER_SHA256 {
        return Err("picotool 2.3.1 executable hash mismatch".into());
    }
    Ok(path)
}

/// Check converter version and supported flags under `repo`. Retain the command evidence in `log` for `tool`.
///
/// A bad digest prevents even the first version query.
/// See [`build_tools::tests::untrusted_converter`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/build_tools.rs).
///
/// # Errors
/// Return a changed executable, missing capability, launch, output or child-status failure.
pub(crate) fn check_converter(
    repo: &Path,
    log: &mut File,
    tool: &'static str,
) -> Result<(), String> {
    let version = run(
        Command::new(converter(repo)?).current_dir(repo).args(["version", "-s"]),
        Duration::from_secs(120),
        log,
        tool,
        "converter-version",
    )?;
    if version != "2.3.1" {
        return Err("picotool 2.3.1 required".into());
    }
    let help = run(
        Command::new(converter(repo)?)
            .current_dir(repo)
            .args(["help", "uf2", "convert"]),
        Duration::from_secs(120),
        log,
        tool,
        "converter-help",
    )?;
    if !help.contains("--family") || !help.contains("--platform") {
        return Err("missing picotool UF2 conversion capabilities".into());
    }
    Ok(())
}

/// Convert an existing local `elf` to a new `uf2` under `repo` without device arguments.
/// Record command bytes in `log` and stage events for `tool`. The caller independently verifies the result.
///
/// An existing UF2 survives a refused conversion byte for byte.
/// See [`build_tools::tests::untrusted_converter`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/build_tools.rs).
///
/// # Errors
/// Return a reused path, changed converter, child, logging or missing-file error.
pub(crate) fn convert(
    repo: &Path,
    elf: &Path,
    uf2: &Path,
    log: &mut File,
    tool: &'static str,
) -> Result<(), String> {
    if !elf.is_absolute()
        || !uf2.is_absolute()
        || !elf.starts_with(repo)
        || !uf2.starts_with(repo)
        || !elf.symlink_metadata().is_ok_and(|info| info.is_file())
        || uf2.try_exists().map_err(|error| error.to_string())?
    {
        return Err("expected a local ELF and fresh UF2 destination".into());
    }
    let _conversion = run(
        Command::new(converter(repo)?)
            .current_dir(repo)
            .args(["uf2", "convert"])
            .arg(elf)
            .arg(uf2)
            .args(["--family", "rp2350-arm-s", "--platform", "rp2350"]),
        Duration::from_secs(120),
        log,
        tool,
        "conversion",
    )?;
    let _unchanged = converter(repo)?;
    if !uf2.symlink_metadata().is_ok_and(|info| info.is_file()) {
        return Err("converter produced no regular UF2 file".into());
    }
    Ok(())
}

/// Return whether `path` names a plain directory without a symbolic link or Windows reparse point.
///
/// A fresh firmware directory permits only one attempt at a given path.
/// See [`probe::build::tests::exclusive_attempt`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/probe/build/tests.rs).
///
/// # Errors
/// Return unavailable metadata instead of treating access errors as missing directories.
pub(crate) fn ordinary_directory(path: &Path) -> Result<bool, String> {
    let metadata = path.symlink_metadata().map_err(|error| error.to_string())?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        if metadata.file_attributes() & 0x0400 != 0 {
            return Ok(false);
        }
    }
    Ok(metadata.is_dir())
}

/// Reserve one new directory named `name` in `family` below `firmware`. Return its path and retain failed attempts.
///
/// Retrying the same attempt cannot replace its original directory.
/// See [`probe::build::tests::exclusive_attempt`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/probe/build/tests.rs).
///
/// # Errors
/// Reject unsafe components, links, non-directories, existing attempts, and I/O failures.
pub(crate) fn reserve(
    firmware: &Path,
    name: &str,
    family: &str,
) -> Result<PathBuf, String> {
    bench::simple(name)?;
    if !matches!(family, "ble-probe-captures" | "bench-captures") || !ordinary_directory(firmware)? {
        return Err("invalid attempt name or firmware root".into());
    }
    let mut parent = firmware.to_owned();
    for component in ["target", family] {
        parent.push(component);
        if let Err(error) = DirBuilder::new().create(&parent)
            && error.kind() != ErrorKind::AlreadyExists
        {
            return Err(format!("capture output directory: {error}"));
        }
        if !ordinary_directory(&parent)? {
            return Err("capture output parent must be an ordinary directory".into());
        }
    }
    let attempt = parent.join(name);
    DirBuilder::new()
        .create(&attempt)
        .map_err(|error| format!("new capture attempt {name}: {error}"))?;
    Ok(attempt)
}

#[cfg(test)]
mod tests {
    //! Shared environment, pin, process and conversion policy failures.
    use std::ffi::OsStr;
    use std::fs;
    use std::path::Path;
    use std::process::Command;

    use super::{ARM_FLAGS, channel, check_converter, configure, convert, converter, owned, toolchain};
    use crate::checks::{Checked as _, check, check_eq};

    /// Keep intended environment settings and strip inherited compiler, target and identity overrides.
    ///
    /// # Errors
    /// Return a fixture or mismatched environment error.
    #[test]
    fn child_settings() -> Result<(), String> {
        for key in [
            "RUSTC",
            "RUSTC_WRAPPER",
            "RUSTFLAGS",
            "RUSTDOCFLAGS",
            "CARGO_BUILD_TARGET",
            "CARGO_TARGET_THUMBV8M_MAIN_NONE_EABIHF_LINKER",
            "CARGO_PROFILE_RELEASE_STRIP",
            "CARGO_ENCODED_RUSTFLAGS",
            "DASHBOARD_CPU_HZ",
            "BLE_PROBE_SOURCE_DIGEST",
            "ble_probe_source_digest",
            "CARGO_FEATURE_DEMO",
        ] {
            check!(owned(OsStr::new(key)), "unexpected inherited override {key}");
        }
        check!(!owned(OsStr::new("PATH")));
        let mut command = Command::new("cargo");
        let compiled = configure(
            &mut command,
            Path::new("firmware"),
            "nightly-test",
            Path::new("attempt/build"),
            2,
            "info",
        );
        let entry = |name: &str| {
            let (_, value) = compiled.get_envs().find(|&(key, _)| key == name)?;
            value
        };
        check_eq!(entry("CARGO_BUILD_JOBS"), Some(OsStr::new("2")));
        check_eq!(entry("CARGO_PROFILE_RELEASE_STRIP"), Some(OsStr::new("none")));
        check_eq!(entry("CARGO_INCREMENTAL"), Some(OsStr::new("0")));
        check_eq!(entry("CARGO_TARGET_DIR"), Some(OsStr::new("attempt/build")));
        check_eq!(entry("DEFMT_LOG"), Some(OsStr::new("info")));
        check_eq!(entry("RUSTUP_TOOLCHAIN"), Some(OsStr::new("nightly-test")));
        check_eq!(entry("RUSTUP_AUTO_INSTALL"), Some(OsStr::new("0")));
        let flags = entry("CARGO_ENCODED_RUSTFLAGS").checked()?.to_str().checked()?;
        check_eq!(flags.split('\u{1F}').collect::<Vec<_>>(), ARM_FLAGS);
        check!(flags.ends_with("-C\u{1F}target-cpu=cortex-m33") && !flags.contains("inline-threshold"));
        Ok(())
    }

    /// Reject duplicate channel spellings and mismatched host or firmware pins.
    ///
    /// # Errors
    /// Return unexpected acceptance or fixture creation errors.
    #[test]
    fn pins() -> Result<(), String> {
        let valid = include_str!("../../../rust-toolchain.toml");
        let pin = channel(valid)?;
        for invalid in [
            "",
            "channel = \"nightly\"",
            "channel = \"nightly-22-12-27\"",
            "channel = \"nightly-2026-12-2a\"",
        ] {
            check!(channel(invalid).is_err());
        }
        check!(channel(&format!("{valid}\n'channel' = \"{pin}\"")).is_err());
        let root = tempfile::tempdir().checked()?;
        let firmware = root.path().join("firmware");
        fs::create_dir_all(&firmware).checked()?;
        fs::write(root.path().join("rust-toolchain.toml"), valid).checked()?;
        let path = firmware.join("rust-toolchain.toml");
        fs::write(&path, valid).checked()?;
        check_eq!(toolchain(root.path())?, pin);
        fs::write(&path, "channel = \"nightly-2001-01-01\"").checked()?;
        check!(toolchain(root.path()).is_err());
        root.close().checked()
    }

    /// Reject absent or untrusted executables before testing the tool's command line.
    ///
    /// # Errors
    /// Return fixture I/O or unexpected converter acceptance.
    #[test]
    fn untrusted_converter() -> Result<(), String> {
        let root = tempfile::tempdir().checked()?;
        let bin = root.path().join("target/configurator-tools/bin");
        check!(converter(root.path()).is_err());
        fs::create_dir_all(&bin).checked()?;
        fs::write(bin.join("picotool.exe"), b"unexpected").checked()?;
        check!(converter(root.path()).is_err());
        let mut log = tempfile::tempfile().checked()?;
        let elf = root.path().join("input.elf");
        let uf2 = root.path().join("output.uf2");
        fs::write(&elf, b"local input").checked()?;
        let refused = check_converter(root.path(), &mut log, "probe-build").err().checked()?;
        check!(refused.contains("hash mismatch"));
        let invalid = convert(root.path(), &elf, &uf2, &mut log, "probe-build")
            .err()
            .checked()?;
        check!(invalid.contains("hash mismatch"));
        check!(!uf2.exists());
        fs::write(&uf2, b"retained").checked()?;
        let collision = convert(root.path(), &elf, &uf2, &mut log, "probe-build")
            .err()
            .checked()?;
        check!(collision.contains("fresh UF2"));
        check_eq!(fs::read(&uf2).checked()?, b"retained");
        check_eq!(log.metadata().checked()?.len(), 0_u64);
        root.close().checked()
    }
}
