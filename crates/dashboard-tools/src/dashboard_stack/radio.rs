//! Conservative synchronous radio poll paths. Future storage is already counted in RAM.
//! Alias deduplication applies to the whole resident path before choosing the largest sibling.

use alloc::collections::BTreeSet;

use super::{Scope, frames, sum};

/// Select the single non-drop-glue function with `tokens` in `scope`.
/// Return its measured address as a singleton.
///
/// Older radio layouts still require one coherent set of task and host boundaries. See
/// [`archived_radio`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/tests/wireless.rs).
///
/// # Errors
/// Reject missing, ambiguous or unmeasured bodies.
fn select(
    scope: &Scope<'_>,
    tokens: &[&str],
) -> Result<BTreeSet<u32>, String> {
    Ok(BTreeSet::from([scope.select(tokens, true)?]))
}

/// Charge the reviewed newer dependency's synchronous pairing children in `scope`.
///
/// An additional worker frame increases the current radio charge, while equal-address aliases count once. See
/// [`current_radio`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/tests/wireless.rs).
///
/// Product, reduction, SEC1 decoding and inversion have separate resident paths.
/// Return the heaviest set including the `key` and `multiply` parents where resident.
///
/// # Errors
/// Reject missing metadata, ambiguous symbols and overflowing path totals.
fn modern(
    scope: &Scope<'_>,
    key: &BTreeSet<u32>,
    multiply: &BTreeSet<u32>,
) -> Result<BTreeSet<u32>, String> {
    let pick = |tokens: &[&str]| select(scope, tokens);
    let public = pick(&["trouble_host", "9SecretKey10public_key"])?;
    let sub = pick(&["p256", "field_impl3sub"])?;
    let subtle = pick(&["subtle", "9black_box", "crypto_bigint"])?;
    let field = scope.branch(
        &BTreeSet::new(),
        &[
            pick(&["p256", "field_impl3add"])?,
            sub.clone(),
            pick(&["crypto_bigint", "18widening_mul_fixed", "p256"])?,
            pick(&["p256", "field_impl17montgomery_reduce"])?,
            subtle.clone(),
        ],
    )?;
    let add = pick(&["primeorder", "EquationAIsMinusThree", "10add_assign"])?;
    let lookup = pick(&["primeorder", "LookupTable", "6select"])?;
    let scalar = scope.branch(
        multiply,
        &[&add | &field, scope.branch(&lookup, &[sub, subtle.clone()])?],
    )?;
    let repr = &pick(&["p256", "FieldElement", "9from_repr"])? | &subtle;
    let decompress = scope.branch(
        &pick(&["primeorder", "AffinePoint", "10decompress"])?,
        &[
            field.clone(),
            repr.clone(),
            pick(&["crypto_bigint", "19mul_montgomery_form", "p256"])?,
        ],
    )?;
    let decode = scope.branch(
        &pick(&["elliptic_curve", "PublicKey", "15from_sec1_point"])?,
        &[decompress, field.clone(), repr],
    )?;
    let combined = scope.branch(
        &pick(&["crypto_bigint", "11lincomb_int"])?,
        &[
            pick(&["crypto_bigint", "28lincomb_int_reduce_shift_mod"])?,
            pick(&["crypto_bigint", "24lincomb_int_reduce_shift"])?,
        ],
    )?;
    let invert = scope.branch(&pick(&["p256", "FieldElement", "5Field6invert"])?, &[combined, subtle])?;
    scope.branch(
        &BTreeSet::new(),
        &[
            scope.branch(key, &[scalar.clone(), decode, invert.clone(), field.clone()])?,
            scope.branch(&public, &[scalar, invert, field])?,
        ],
    )
}

/// Return the largest synchronous radio path in bytes for `scope`, or no bound if
/// neither a BLE owner nor a radio task is present.
///
/// Older radio layouts still require one coherent set of task and host boundaries. See
/// [`archived_radio`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/tests/wireless.rs).
///
/// # Errors
/// Reject a mixed dependency shape, partial task, incomplete frames or overflowing path.
pub(super) fn poll(scope: &Scope<'_>) -> Result<Option<u32>, String> {
    if !scope.has(&["radio_task_task"]) && !scope.has(&["pico25tasks3ble"]) {
        return Ok(None);
    }
    let task = frames::task(scope.elf, scope.sizes, "radio_task_task")?;
    let pick = |tokens: &[&str]| select(scope, tokens);
    let host = if scope.has(&["3ble4host", "Future4poll"]) {
        pick(&["embassy_futures", "3ble4host", "Future4poll"])?
    } else {
        // Join::poll owns the inlined host select and is already included by task charging.
        let _join = scope.select(&["embassy_futures", "4Join", "radio_task_task", "Future4poll"], true)?;
        BTreeSet::new()
    };
    let connected = pick(&["embassy_futures", "3ble17connection_events", "Future4poll"])?;
    let current = scope.has(&["field_impl17montgomery_reduce"]) || scope.has(&["safegcd"]);
    if current && (scope.has(&["6Double6double"]) || scope.has(&["6fe_mul"])) {
        return Err("mixed legacy/current radio crypto shape".into());
    }
    let key = pick(&["trouble_host", "9SecretKey6dh_key"])?;
    let multiply = pick(&["primeorder", "ProjectivePoint", "3Mul", "3mul"])?;
    let (crypto, rx, control) = if current {
        (
            modern(scope, &key, &multiply)?,
            pick(&["trouble_host", "8RxRunner", "9run_inner"])?,
            pick(&["trouble_host", "13ControlRunner", "9run_inner0"])?,
        )
    } else {
        let double = pick(&["primeorder", "ProjectivePoint", "6Double6double"])?;
        let field = pick(&["p256", "6fe_mul"])?;
        (
            &(&key | &multiply) | &(&double | &field),
            pick(&["trouble_host", "8RxRunner", "16run_with_handler"])?,
            pick(&["trouble_host", "13ControlRunner", "3run0"])?,
        )
    };
    let pairing = &(&pick(&["trouble_host", "7Pairing12handle_input"])?
        | &pick(&["trouble_host", "10peripheral", "7Pairing10transition"])?)
        | &crypto;
    let security = scope.branch(
        &(&pick(&["trouble_host", "23handle_security_channel"])? | &pairing),
        &[rx, control],
    )?;
    let serial = scope.branch(
        &pick(&["pico25tasks3ble", "6Serial7receive"])?,
        &[
            pick(&["pico25tasks3ble", "6Serial8transact"])?,
            pick(&["pico25tasks3ble", "6Serial3gap"])?,
        ],
    )?;
    let app = scope.branch(
        &connected,
        &[serial, &pick(&["trouble_host", "16request_security"])? | &pairing],
    )?;
    let resident = scope.branch(
        &BTreeSet::new(),
        &[
            &host | &security,
            &host | &app,
            pick(&["5cyw43", "6Runner", "2rx"])?,
            pick(&["5cyw43", "6Runner", "4init0"])?,
        ],
    )?;
    // 4096 bytes for reviewed remaining bus, logging, runtime and memory children.
    Ok(Some(sum(&[task, frames::charge(scope.sizes, &resident)?, 4096])?))
}
