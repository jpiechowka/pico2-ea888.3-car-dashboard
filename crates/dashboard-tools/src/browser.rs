//! Isolated Studio browser test server and opt-in native helper contract exercise.
//! Use trusted local binaries and a fresh Trunk browser-tests build. No `WebDriver` or global profile changes.
use core::net::Ipv4Addr;
use core::time::Duration;
use std::ffi::{OsStr, OsString};
use std::net::TcpListener;
use std::path::Path;
use std::process::Command;

use self::owned::Program;
use crate::event;

pub mod helper;
mod owned;
mod server;
#[cfg(test)]
mod tests;
mod wire;

/// One browser executable and optional arguments. The executable never receives raw pass-through arguments.
const USAGE: &str = "usage: dashboard-tools browser-tests --browser PATH [--dist DIRECTORY] [--timeout SECONDS] \
                     [--window-size WIDTH,HEIGHT]";

/// Inputs for one isolated headless run, with no side effects on option errors.
struct Launch<'args> {
    /// Trusted browser program, kept separate from arguments.
    browser: &'args OsStr,
    /// Directory produced by Trunk with the browser test feature.
    dist: &'args Path,
    /// Wall time for startup and all reports.
    timeout: Duration,
    /// Validated width and height in pixels.
    viewport: &'args str,
}

impl<'args> Launch<'args> {
    /// Return the launch settings from `args`. Default to the repository-relative test build output.
    ///
    /// Missing, duplicated and malformed options fail before the browser starts.
    /// See [`browser::tests::arguments`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/browser/tests.rs).
    ///
    /// # Errors
    /// Return usage information if an option is repeated, missing, invalid or ambiguous.
    fn parse(args: &'args [OsString]) -> Result<Self, String> {
        let mut words = args.iter();
        let mut browser = None;
        let mut dist = None;
        let mut timeout = None;
        let mut viewport = None;
        while let Some(key) = words.next() {
            let value = words.next().filter(|arg| !arg.is_empty()).ok_or(USAGE)?;
            match key.to_str() {
                Some("--browser") if browser.is_none() => browser = Some(value.as_os_str()),
                Some("--dist") if dist.is_none() => dist = Some(Path::new(value)),
                Some("--timeout") if timeout.is_none() => {
                    let seconds = value
                        .to_str()
                        .and_then(|text| text.parse::<u64>().ok())
                        .filter(|&n| n > 0)
                        .ok_or(USAGE)?;
                    timeout = Some(Duration::from_secs(seconds));
                }
                Some("--window-size") if viewport.is_none() => {
                    let text = value.to_str().ok_or(USAGE)?;
                    let (width, height) = text.split_once(',').ok_or(USAGE)?;
                    let valid_side = |side: &str| {
                        side.bytes().all(|digit| digit.is_ascii_digit())
                            && side.parse::<u16>().is_ok_and(|pixels| pixels > 0)
                    };
                    if !valid_side(width) || !valid_side(height) {
                        return Err(USAGE.into());
                    }
                    viewport = Some(text);
                }
                _ => return Err(USAGE.into()),
            }
        }
        Ok(Self {
            browser: browser.ok_or(USAGE)?,
            dist: dist.unwrap_or_else(|| Path::new("configurator/target/browser-tests")),
            timeout: timeout.unwrap_or(Duration::from_secs(90)),
            viewport: viewport.unwrap_or("1440,1000"),
        })
    }

    /// Return a fresh browser command using temporary `profile` and a loopback `port`.
    ///
    /// A narrow viewport and a profile path containing spaces remain separate arguments.
    /// See [`browser::tests::arguments`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/browser/tests.rs).
    fn command(
        &self,
        profile: &Path,
        port: u16,
    ) -> Command {
        let mut user_data = OsString::from("--user-data-dir=");
        user_data.push(profile);
        let mut command = Command::new(self.browser);
        let _launch = command
            .args([
                "--enable-logging=stderr",
                "--headless=new",
                "--disable-gpu",
                "--no-first-run",
                "--no-default-browser-check",
                "--disable-background-networking",
                "--disable-extensions",
            ])
            .arg(format!("--window-size={}", self.viewport))
            .arg(user_data)
            .arg(format!("http://127.0.0.1:{port}/?browser-tests=1"));
        command
    }
}

/// Run the isolated browser suite with `args`. Close the temporary profile only after joining the browser tree.
///
/// Even with valid local assets, a missing browser executable cannot produce a pass.
/// See [`browser::tests::no_contact_after_failed_startup`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/browser/tests.rs).
///
/// # Errors
/// Return setup, server, process, timeout, malformed result, failed test or profile-removal errors.
pub(crate) fn run(args: &[OsString]) -> Result<(), String> {
    let launch = Launch::parse(args)?;
    let server = server::Server::load(launch.dist)?;
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|error| format!("browser bind: {error}"))?;
    let port = listener.local_addr().map_err(|error| error.to_string())?.port();
    let profile = tempfile::Builder::new()
        .prefix("studio-browser-test-")
        .tempdir()
        .map_err(|error| error.to_string())?;
    event(
        "browser-tests",
        "listen",
        format_args!("loopback_port={port} viewport={}", launch.viewport),
    )?;
    let result = owned::exercise(
        Program::Browser,
        &mut launch.command(profile.path(), port),
        launch.timeout,
        |control| server.serve(&listener, control),
    );
    match (result, profile.close()) {
        (Ok(()), Ok(())) => event("browser-tests", "complete", format_args!("PASS browser failure suite")),
        (Err(failure), Ok(())) => Err(failure),
        (outcome, Err(error)) => {
            Err(format!(
                "{}; profile cleanup: {error}",
                outcome.err().as_deref().unwrap_or("suite passed")
            ))
        }
    }
}
