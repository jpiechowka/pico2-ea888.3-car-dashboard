//! Exact picotool 2.3.1 completion grammar, independent of display logs.
//!
//! The [progress bar](https://github.com/raspberrypi/picotool/blob/2.3.1/main.cpp#L4590-L4621)
//! writes CR after every change, then a newline on destruction.
//!
//! # Examples
//!
//! ```
//! use studio_helper::flash_output::{Command, complete};
//! assert!(
//!     !complete(Command::Verify, Some(0_i32), b"  OK\n", &[], 1),
//!     "a marker alone cannot prove verification"
//! );
//! ```

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Pinned operation whose unmodified raw completion output is admitted.
///
/// # Examples
///
/// ```
/// use studio_helper::flash_output::{Command, complete};
/// let bytes = b"The device was rebooted into application mode.\n";
/// assert!(
///     complete(Command::Reboot, Some(0_i32), bytes, &[], 0),
///     "reboot receipt"
/// );
/// assert!(
///     !complete(Command::Load, Some(0_i32), bytes, &[], 1),
///     "reboot cannot prove a write"
/// );
/// ```
pub enum Command {
    /// Flash load with one completed progress group per qualified image range.
    Load,
    /// Independent flash verify with completed progress and OK marker per range.
    Verify,
    /// Explicit application-mode ARM reboot with one exact success line.
    Reboot,
}

/// Return one record's percentage and bytes remaining after the terminating CR.
///
/// Check the exact `prefix`, bar length, fill ratio and decimal spelling in
/// `input`. Missing CR, malformed ASCII or an overlong record returns `None`.
/// [`mismatched_bars_and_numbers_fail`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/flash_output.rs)
/// rejects the otherwise plausible `01%` spelling.
fn progress<'stream>(
    input: &'stream [u8],
    prefix: &[u8],
) -> Option<(u8, &'stream [u8])> {
    use core::str::from_utf8;
    let end = input.iter().take(129).position(|byte| *byte == b'\r')?;
    let (record, rest) = input.split_at_checked(end)?;
    let body = record.strip_prefix(prefix)?.strip_prefix(b"[")?;
    let (bar, suffix) = body.split_at_checked(30)?;
    let number = suffix.strip_prefix(b"]  ")?.strip_suffix(b"%")?;
    if number.is_empty()
        || number.len() > 3
        || (number.len() > 1 && number.starts_with(b"0"))
        || !number.iter().all(u8::is_ascii_digit)
    {
        return None;
    }
    let percent = from_utf8(number).ok()?.parse::<u8>().ok()?;
    if percent > 100 {
        return None;
    }
    // picotool computes floor(width * percentage / 100) with a 30-cell bar.
    let filled = usize::from(percent).checked_mul(30)?.checked_div(100)?;
    let (done, blank) = bar.split_at_checked(filled)?;
    if !done.iter().all(|cell| *cell == b'=') || !blank.iter().all(|cell| *cell == b' ') {
        return None;
    }
    Some((percent, rest.strip_prefix(b"\r")?))
}

/// Strip one LF or CRLF from `input`, returning `None` if incomplete.
///
/// [`exact_complete_groups_and_windows_exit_codes`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/flash_output.rs)
/// covers both newline forms and every truncated prefix.
fn newline(input: &[u8]) -> Option<&[u8]> { input.strip_prefix(b"\r\n").or_else(|| input.strip_prefix(b"\n")) }

/// Return whether the raw child output confirms the selected `command`.
///
/// Require zero exit `code`, empty `stderr` and at most 16 MiB ASCII `stdout`.
/// Load and verify must report exactly `ranges` groups (1..=1024), each
/// increasing strictly from 0 to 100. Verify requires an OK marker per group.
/// Reboot ignores the range count and accepts only the application-mode line.
/// A confirmed reboot request cannot establish application execution.
///
/// # Examples
///
/// ```
/// use studio_helper::flash_output::{Command, complete};
/// let load = b"Loading into Flash:   [                              ]  0%\r\
///              Loading into Flash:   [==============================]  100%\r\n";
/// assert!(
///     complete(Command::Load, Some(0_i32), load, &[], 1),
///     "one complete group"
/// );
/// assert!(
///     !complete(Command::Load, Some(0_i32), load, &[], 2),
///     "missing range"
/// );
/// ```
#[inline]
#[must_use = "a false result must stop dispatch before the next stage"]
pub fn complete(
    command: Command,
    code: Option<i32>,
    stdout: &[u8],
    stderr: &[u8],
    ranges: usize,
) -> bool {
    if code != Some(0_i32) || !stderr.is_empty() || stdout.len() > 16 * 1024 * 1024 || !stdout.is_ascii() {
        return false;
    }
    let prefix: &[u8] = match command {
        Command::Load => b"Loading into Flash:   ",
        Command::Verify => b"Verifying Flash:      ",
        Command::Reboot => {
            return stdout
                .strip_prefix(b"The device was rebooted into application mode.")
                .and_then(newline)
                .is_some_and(<[u8]>::is_empty);
        }
    };
    if !(1..=1024).contains(&ranges) {
        return false;
    }
    let mut rest = stdout;
    for _ in 0..ranges {
        let Some((0, initial_tail)) = progress(rest, prefix) else {
            return false;
        };
        rest = initial_tail;
        let mut previous = 0_u8;
        while previous < 100 {
            let Some((percent, tail)) = progress(rest, prefix) else {
                return false;
            };
            if percent <= previous {
                return false;
            }
            rest = tail;
            previous = percent;
        }
        let Some(after_group) = newline(rest) else {
            return false;
        };
        rest = after_group;
        if command == Command::Verify {
            let Some(verified) = rest.strip_prefix(b"  OK").and_then(newline) else {
                return false;
            };
            rest = verified;
        }
    }
    rest.is_empty()
}

#[cfg(test)]
mod tests {
    //! Raw output fixtures. No process or USB operation runs here.
    use core::fmt::Write as _;

    use super::{Command, complete};
    use crate::fixture_checks::{Checked as _, check};

    /// Return a progress group for `command`, using CRLF suffixes when `windows` is set.
    ///
    /// # Errors
    /// Return formatting failures and reject reboot, which has no progress bar.
    fn group(
        command: Command,
        windows: bool,
    ) -> Result<Vec<u8>, String> {
        let prefix = match command {
            Command::Load => "Loading into Flash:   ",
            Command::Verify => "Verifying Flash:      ",
            Command::Reboot => return Err("Reboot has no progress".to_owned()),
        };
        let mut text = String::new();
        for (percent, fill) in [(0_u8, 0_usize), (1_u8, 0_usize), (50_u8, 15_usize), (100_u8, 30_usize)] {
            write!(text, "{prefix}[{:<30}]  {percent}%\r", "=".repeat(fill)).checked()?;
        }
        text.push_str(if windows { "\r\n" } else { "\n" });
        if command == Command::Verify {
            text.push_str(if windows { "  OK\r\n" } else { "  OK\n" });
        }
        Ok(text.into_bytes())
    }

    /// Require exact group counts, exit status, termination and progress bytes.
    ///
    /// # Errors
    /// Return the first rejected valid group or accepted malformed/truncated group.
    #[test]
    fn exact_complete_groups_and_windows_exit_codes() -> Result<(), String> {
        for command in [Command::Load, Command::Verify] {
            for windows in [false, true] {
                let mut raw = group(command, windows)?;
                raw.extend(group(command, windows)?);
                check!(complete(command, Some(0_i32), &raw, &[], 2));
                check!(!complete(command, Some(0_i32), &raw, &[], 1));
                check!(!complete(command, Some(-11_i32), &raw, &[], 2));
                check!(!complete(command, None, &raw, &[], 2));
                check!(!complete(command, Some(0_i32), &raw, b"\x1b", 2));
                for end in 0..raw.len() {
                    let prefix = raw.get(..end).checked()?;
                    check!(!complete(command, Some(0_i32), prefix, &[], 2), "truncated at {end}");
                }
                let mut wrong_prefix = raw.clone();
                *wrong_prefix.first_mut().checked()? = b'X';
                check!(!complete(command, Some(0_i32), &wrong_prefix, &[], 2));
                for at in 0..raw.len() {
                    let mut corrupted = raw.clone();
                    *corrupted.get_mut(at).checked()? = 0xFF;
                    check!(!complete(command, Some(0_i32), &corrupted, &[], 2), "corrupt at {at}");
                }
                raw.extend_from_slice(b"  OK\n");
                check!(!complete(command, Some(0_i32), &raw, &[], 2));
            }
        }
        Ok(())
    }

    /// Distinguish application reboot from BOOTSEL and missing verification.
    ///
    /// # Errors
    /// Return a mismatch in command-specific completion evidence.
    #[test]
    fn reboot_and_no_ranges_cannot_manufacture_verification() -> Result<(), String> {
        check!(complete(
            Command::Reboot,
            Some(0_i32),
            b"The device was rebooted into application mode.\r\n",
            &[],
            0
        ));
        check!(!complete(
            Command::Verify,
            Some(0_i32),
            b"No ranges to verify.\n",
            &[],
            0
        ));
        check!(!complete(
            Command::Reboot,
            Some(0_i32),
            b"The device was rebooted into BOOTSEL mode.\n",
            &[],
            0
        ));
        Ok(())
    }

    /// Check exact fill, canonical percentages, strict progress and range bounds.
    ///
    /// # Errors
    /// Return a fixture failure or the first malformed receipt that was admitted.
    #[test]
    fn mismatched_bars_and_numbers_fail() -> Result<(), String> {
        let receipt = String::from_utf8(group(Command::Load, false)?).checked()?;
        for changed in ["01%", "+1%", "0%", "100%", "101%", "256%"] {
            let invalid = receipt.replace("  1%", &format!("  {changed}"));
            check!(
                !complete(Command::Load, Some(0_i32), invalid.as_bytes(), &[], 1),
                "accepted {changed}"
            );
        }
        let changed = receipt.replace("===== ", "====  ");
        check!(!complete(Command::Load, Some(0_i32), changed.as_bytes(), &[], 1));
        for count in [0_usize, 1024, 1025] {
            let all = receipt.repeat(count);
            check!(
                complete(Command::Load, Some(0_i32), all.as_bytes(), &[], count) == (count == 1024),
                "range count {count}"
            );
        }
        Ok(())
    }
}
