//! One set of fixture diagnostics per package, shared by its test targets.
use super::support::{Checked as _, check, check_eq};

/// Returns success when borrowed values, failures and absence preserve caller context.
///
/// # Errors
/// Returns an error if the wrong value, diagnostic, or source location is used.
#[test]
fn fixture_errors_point_to_the_caller() -> Result<(), String> {
    let source = String::from("display");
    check_eq!(Some(&source).checked()?, &source);
    check_eq!(Ok::<_, u8>(42_u16).checked()?, 42_u16);
    let absent = None::<u8>.checked().err().checked()?;
    check!(absent.contains(file!()) && absent.contains("required fixture element is missing"));
    let rejected = Err::<u8, _>("bad CRC").checked().err().checked()?;
    check!(rejected.contains(file!()) && rejected.contains("bad CRC"));
    Ok(())
}

/// Returns success when a false expression runs once and preserves its context.
///
/// # Errors
/// Returns a diagnostic if the mismatch omits the seed, expression or caller.
#[test]
fn failed_condition_preserves_context() -> Result<(), String> {
    let mut advances = 0_u8;
    let mut verify = || -> Result<(), String> {
        advances = advances.saturating_add(1);
        check!(advances == 0, "seed {}", 71_u8);
        Ok(())
    };
    let message = verify().err().checked()?;
    check_eq!(advances, 1_u8);
    check!(message.contains(file!()) && message.contains("advances") && message.contains("seed 71"));
    Ok(())
}

/// Returns success when a mismatched comparison includes both counters and context.
///
/// # Errors
/// Returns a diagnostic if comparison reports the wrong order or loses the seed.
#[test]
fn comparison_reports_both_values() -> Result<(), String> {
    let observed = 4_u8;
    let verify = || -> Result<(), String> {
        check_eq!(observed, 5_u8, "trial {}", 21_u8);
        Ok(())
    };
    let message = verify().err().checked()?;
    check!(message.contains(file!()) && message.contains("actual 4, expected 5") && message.contains("trial 21"));
    Ok(())
}
