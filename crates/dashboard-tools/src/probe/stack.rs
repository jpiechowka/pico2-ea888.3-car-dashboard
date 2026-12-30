//! Stack bounds for all three utility policies. The named paths include compiler-outlined shims.
use alloc::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use crate::frames;
use crate::image::Elf;

/// Conservative named paths, independent of aggregate limits. All figures are bytes.
#[derive(Debug, Serialize)]
pub(super) struct Stack {
    /// Proof scope, never a physical high-water observation.
    method: &'static str,
    /// Per-path charges including nested-child allowances.
    bounds: Bounds,
    /// Minimum main-core reserve.
    core0_reserve: u32,
    /// Entire dedicated render stack.
    core1_bytes: u32,
    /// Minimum render reserve.
    core1_reserve: u32,
    /// All unique emitted frame bytes.
    emitted_frame_total: u32,
    /// Unique frames outside radio owners.
    nonradio_frame_total: u32,
    /// Largest single emitted frame.
    largest_emitted_frame: u32,
}

/// Startup, control, transport and rendering path totals in bytes.
#[derive(Debug, Serialize)]
struct Bounds {
    /// Main task plus resident boot calls.
    boot: u32,
    /// Maximum of all core-zero control tasks plus nested calls.
    core0: u32,
    /// Radio poll, construction and protocol allowance.
    radio: u32,
    /// Resident render entry, closures and UI poll with nested drawing.
    render: u32,
}

/// Return a checked total for `bytes` plus fixed `children` allowance in bytes.
///
/// # Errors
/// Return an error if the sum cannot be represented.
fn add(
    bytes: u32,
    children: u32,
) -> Result<u32, String> {
    bytes
        .checked_add(children)
        .ok_or_else(|| "frame accounting overflow".into())
}

/// Validate `bounds` against core-zero `headroom` bytes, fixed core-one capacity and aggregate `sizes`.
/// Exclude only the addresses in `radio` from the non-radio subtotal. Return the checked account.
///
/// # Errors
/// Missing metadata, arithmetic overflow or any budget violation rejects the entire image.
fn limits(
    bounds: Bounds,
    headroom: u32,
    sizes: &BTreeMap<u32, u32>,
    radio: &BTreeSet<u32>,
) -> Result<Stack, String> {
    let mut total = 0_u32;
    let mut other = 0_u32;
    let largest = sizes.values().max().copied().ok_or("missing frames")?;
    for (&address, &size) in sizes {
        total = add(total, size)?;
        if !radio.contains(&address) {
            other = add(other, size)?;
        }
    }
    if largest > 8192 || total > 20480 || other > 12288 {
        return Err(format!(
            "utility frames exceed review: largest={largest}/8192 total={total}/20480 nonradio={other}/12288"
        ));
    }
    let peak = bounds.boot.max(bounds.core0).max(bounds.radio);
    if headroom < 0x0001_0000 || add(peak, 8192)? > headroom || add(bounds.render, 4096)? > 0x8000 {
        return Err(format!(
            "utility stack reserve violated: peak={peak} headroom={headroom} render={}",
            bounds.render
        ));
    }
    Ok(Stack {
        method: "conservative_named_paths",
        bounds,
        core0_reserve: 8192,
        core1_bytes: 0x8000,
        core1_reserve: 4096,
        emitted_frame_total: total,
        nonradio_frame_total: other,
        largest_emitted_frame: largest,
    })
}

/// Return true for a direct `name` of the published render entry, excluding closures and executor shims.
fn entry(name: &str) -> bool {
    name == "probe_core1"
        || name
            .strip_prefix("_RNvCs")
            .and_then(|tail| tail.split_once('_'))
            .is_some_and(|(id, body)| {
                !id.is_empty()
                    && id.bytes().all(|byte| byte.is_ascii_alphanumeric())
                    && matches!(
                        body,
                        "9ble_probe11probe_core1" | "12ngm_identity11probe_core1" | "13ngm_collector11probe_core1"
                    )
            })
}

/// Charge all utility paths in `elf` and return validated bounds against `headroom` in bytes.
///
/// # Errors
/// Missing or ambiguous shims, invalid metadata and unreviewed sizes reject the image.
pub(super) fn check(
    elf: &Elf,
    headroom: u32,
) -> Result<Stack, String> {
    let sizes = frames::read(elf)?;
    let task = |token| frames::task(elf, &sizes, token);
    let mut max_control = 0_u32;
    for name in [
        "probe_display_task",
        "probe_inputs_task",
        "probe_encoder_task",
        "probe_supervisor_task",
        "probe_storage_task",
        "probe_usb_device_task",
        "probe_usb_capture_task",
    ] {
        max_control = max_control.max(task(name)?);
    }
    let mut main = BTreeSet::new();
    let mut radio = BTreeSet::new();
    let mut render = BTreeSet::new();
    for symbol in elf.functions() {
        let address = symbol.value & !1;
        if entry(&symbol.name) {
            let _added = main.insert(address);
        }
        if symbol.name.contains("probe_core1") {
            let _added = render.insert(address);
        }
        if [
            "5radio",
            "14identity_radio",
            "13identity_flow",
            "15collection_flow",
            "cyw43",
            "trouble_host",
            "bt_hci",
        ]
        .iter()
        .any(|token| symbol.name.contains(token))
        {
            let _added = radio.insert(address);
        }
    }
    if main.len() != 1 {
        return Err("missing or ambiguous core1 render entry".into());
    }
    let bounds = Bounds {
        boot: add(task("embassy_main_task")?, 0x4000)?,
        core0: add(max_control, 0x4000)?,
        radio: add(task("probe_radio_task")?, 24576)?,
        render: add(add(frames::charge(&sizes, &render)?, task("probe_ui_task")?)?, 0x4000)?,
    };
    limits(bounds, headroom, &sizes, &radio)
}

#[cfg(test)]
mod tests {
    //! Exact budget endpoints and symbol ownership.
    use alloc::collections::{BTreeMap, BTreeSet};

    use super::{Bounds, entry, limits};
    use crate::checks::check;
    /// Return path charges at the exact 64 KiB headroom boundary.
    const fn accepted() -> Bounds {
        Bounds {
            boot: 57344,
            core0: 57344,
            radio: 57344,
            render: 0x7000,
        }
    }
    /// Exercise individual, aggregate, partition and reserve failures.
    ///
    /// # Errors
    /// Return a fixture mismatch.
    #[test]
    fn exact_limits() -> Result<(), String> {
        let sizes = BTreeMap::from([(0, 8192), (2, 8192), (4, 4096)]);
        let radio = BTreeSet::from([0]);
        let _good = limits(accepted(), 0x0001_0000, &sizes, &radio)?;
        check!(limits(accepted(), 0xFFFF, &sizes, &radio).is_err());
        for bounds in [
            Bounds {
                boot: 57345,
                ..accepted()
            },
            Bounds {
                core0: 57345,
                ..accepted()
            },
            Bounds {
                radio: u32::MAX,
                ..accepted()
            },
            Bounds {
                render: 28673,
                ..accepted()
            },
        ] {
            check!(limits(bounds, 0x0001_0000, &sizes, &radio).is_err());
        }
        check!(limits(accepted(), 0x0001_0000, &sizes, &BTreeSet::new()).is_err());
        check!(limits(accepted(), 0x0001_0000, &BTreeMap::from([(0, 8193)]), &radio).is_err());
        check!(
            limits(
                accepted(),
                0x0001_0000,
                &BTreeMap::from([(0, 8192), (2, 8192), (4, 4097)]),
                &BTreeSet::from([0, 2])
            )
            .is_err()
        );
        Ok(())
    }
    /// Return a fixture error for any closure alias or unsupported entry.
    ///
    /// # Errors
    /// Report a missing direct entry or accepted surrogate.
    #[test]
    fn direct_entries() -> Result<(), String> {
        for body in ["9ble_probe", "12ngm_identity", "13ngm_collector"] {
            let name = format!("_RNvCs123AB_{body}11probe_core1");
            check!(entry(&name));
            check!(!entry(&format!("{name}0")));
        }
        check!(entry("probe_core1"));
        check!(!entry("_RNvCs_9ble_probe11probe_core1"));
        Ok(())
    }
}
