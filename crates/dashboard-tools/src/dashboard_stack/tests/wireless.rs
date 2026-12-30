//! Captured BLE synchronous call-tree alternatives and missing-frame controls.
use super::Capture;
use crate::checks::{Checked as _, check, check_eq};
use crate::dashboard_stack::{legacy, radio};

/// Require and return the radio poll bytes of `capture`.
///
/// # Errors
/// Return any malformed or missing radio evidence.
fn poll(capture: &Capture) -> Result<u32, String> { radio::poll(&capture.scope()?)?.checked() }

/// Preserve both older dependency layouts, task aliases and the inlined host boundary.
///
/// # Errors
/// Return lost charges or acceptance of a mixed or incomplete owner.
#[test]
fn archived_radio() -> Result<(), String> {
    let orientation = Capture::file("orientation-stack-demo280.json")?;
    check_eq!(radio::poll(&orientation.scope()?)?, None);
    let compact = Capture::file("ble-stack-compact.json")?;
    check_eq!(poll(&compact)?, 16_856_u32);
    let baseline = legacy::configuration(&compact.scope()?)?;
    check!(baseline > 0);
    for token in ["15decode_in_place4next", "15serialize_field"] {
        let mut larger = compact.clone();
        let body = compact.body(&[token, "3ble11BleSettings"])?;
        larger.grow(&[&body.name], 10_000)?;
        check!(legacy::configuration(&larger.scope()?)? > baseline);
        larger.unmeasure(body)?;
        check!(legacy::configuration(&larger.scope()?).is_err());
    }
    let mut partial = compact.clone();
    partial
        .elf
        .symbols
        .retain(|entry| !entry.name.contains("radio_task_task"));
    check!(radio::poll(&partial.scope()?).is_err());
    let mut changed = compact.clone();
    changed.set(&["6Serial8transact"], 20_000)?;
    let bound = poll(&changed)?;
    changed.set(&["6Serial3gap"], 20_000)?;
    check_eq!(poll(&changed)?, bound);
    changed.grow(&["6Serial3gap"], 256)?;
    check_eq!(poll(&changed)?, bound.checked_add(256).checked()?);
    for token in [
        "9SecretKey6dh_key",
        "6Double6double",
        "6fe_mul",
        "16run_with_handler",
        "7Pairing12handle_input",
    ] {
        let mut altered = compact.clone();
        let body = compact.body(&[token])?;
        altered.unmeasure(body)?;
        check!(poll(&altered).is_err());
        altered.omit(body);
        check!(poll(&altered).is_err());
    }
    let mut mutex = Capture::file("ble-stack-mutex.json")?;
    check_eq!(poll(&mutex)?, 16_656_u32);
    mutex.grow(&["4Join", "Future4poll"], 1024)?;
    check_eq!(poll(&mutex)?, 17_680_u32);
    let join = mutex.body(&["4Join", "Future4poll"])?.clone();
    mutex.omit(&join);
    check!(poll(&mutex).is_err());
    let mut mixed = compact;
    mixed.add("p256_field_impl17montgomery_reduce", 0x3000_0000, 4, 8);
    check!(poll(&mixed).is_err());
    Ok(())
}

/// Check each independently recorded worker in the current BLE path. Growth must
/// affect the aggregate and equal-address aliases count once.
///
/// # Errors
/// Return a lost, duplicated, undercounted or wrongly rejected path.
#[test]
fn current_radio() -> Result<(), String> {
    let capture = Capture::file("ble-stack-p256-014.json")?;
    check_eq!(poll(&capture)?, 21_024_u32);
    let boundaries: &[&[&str]] = &[
        &["trouble_host", "9SecretKey6dh_key"],
        &["trouble_host", "9SecretKey10public_key"],
        &["primeorder", "ProjectivePoint", "3Mul", "3mul"],
        &["primeorder", "EquationAIsMinusThree", "10add_assign"],
        &["primeorder", "LookupTable", "6select"],
        &["p256", "field_impl3add"],
        &["p256", "field_impl3sub"],
        &["p256", "field_impl17montgomery_reduce"],
        &["crypto_bigint", "18widening_mul_fixed"],
        &["elliptic_curve", "PublicKey", "15from_sec1_point"],
        &["primeorder", "AffinePoint", "10decompress"],
        &["p256", "FieldElement", "9from_repr"],
        &["subtle", "9black_box", "crypto_bigint"],
        &["crypto_bigint", "19mul_montgomery_form"],
        &["p256", "FieldElement", "5Field6invert"],
        &["crypto_bigint", "28lincomb_int_reduce_shift_mod"],
        &["crypto_bigint", "24lincomb_int_reduce_shift"],
        &["crypto_bigint", "11lincomb_int"],
        &["trouble_host", "8RxRunner", "9run_inner"],
        &["trouble_host", "13ControlRunner", "9run_inner0"],
        &["trouble_host", "23handle_security_channel"],
        &["trouble_host", "7Pairing12handle_input"],
        &["trouble_host", "10peripheral", "7Pairing10transition"],
        &["trouble_host", "16request_security"],
        &["embassy_futures", "3ble17connection_events", "Future4poll"],
        &["pico25tasks3ble", "6Serial7receive"],
        &["pico25tasks3ble", "6Serial8transact"],
        &["pico25tasks3ble", "6Serial3gap"],
        &["5cyw43", "6Runner", "2rx"],
        &["5cyw43", "6Runner", "4init0"],
    ];
    for tokens in boundaries {
        let body = capture.body(tokens)?;
        let mut changed = capture.clone();
        changed.unmeasure(body)?;
        check!(poll(&changed).is_err());
        changed.omit(body);
        check!(poll(&changed).is_err());
        let mut overlap = capture.clone();
        overlap.add(&format!("{}.extra", body.name), 0x3100_0000, 4, 8);
        check!(poll(&overlap).is_err());
        let mut alias = capture.clone();
        let mut alternate = body.clone();
        alternate.name.push_str(".alias");
        alias.elf.symbols.push(alternate);
        check_eq!(poll(&alias)?, 21_024_u32);
        let mut larger = capture.clone();
        larger.grow(tokens, 30_000)?;
        check!(poll(&larger)? > 31_024);
    }
    let mut mixed = capture;
    mixed.add("p256_6fe_mul", 0x3200_0000, 4, 8);
    check!(poll(&mixed).is_err());
    Ok(())
}
