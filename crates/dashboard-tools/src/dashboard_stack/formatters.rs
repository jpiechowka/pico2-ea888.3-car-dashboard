//! Exact debug formatter identities and relocation checks for additional host placements.
//! Normalize only the reviewed move pairs and branch sites after validating each instruction.
use alloc::collections::{BTreeMap, BTreeSet};
use core::fmt::Write as _;
use std::env;

use super::{Scope, owner, pattern};
use crate::sha;

/// A fixed compiler-generated debug specialization and its reviewed relocations.
#[derive(Clone, Copy)]
pub(super) struct Spec {
    /// Rust v0 primitive tag.
    pub tag: char,
    /// Expected code and frame bytes.
    pub sizes: (u32, u32),
    /// Lower and upper move offsets in bytes, with the exact literal they reference.
    pub moves: &'static [(usize, usize, &'static [u8])],
    /// Relative call or tail offsets with reviewed callee roles.
    pub calls: &'static [(usize, &'static str)],
    /// Lowercase SHA-256 after checked relocation normalization.
    pub digest: &'static str,
}
/// Lowercase digit table read by the integer formatting path.
const LOWER: &[u8] = b"0123456789abcdef";
/// Uppercase digit table read by the integer formatting path.
const UPPER: &[u8] = b"0123456789ABCDEF";
/// Consecutive two-digit decimal pairs used by the one-byte specialization.
const DECIMAL:&[u8]=b"00010203040506070809101112131415161718192021222324252627282930313233343536373839404142434445464748495051525354555657585960616263646566676869707172737475767778798081828384858687888990919293949596979899";
/// Approved exact specializations in canonical boolean, byte, halfword and unit order.
pub(super) const SPECS: [Spec; 4] = [
    Spec {
        tag: 'b',
        sizes: (38, 0),
        moves: &[(10, 14, b"true"), (24, 28, b"false")],
        calls: &[(20, "pad"), (34, "pad")],
        digest: "b4572aca1b1530287e95bbd28007d3ca5691ecdaa1e21ce6df6626a58a74b99d",
    },
    Spec {
        tag: 'h',
        sizes: (288, 32),
        moves: &[(20, 26, DECIMAL), (66, 74, LOWER), (102, 110, UPPER), (246, 250, b"0x")],
        calls: &[(214, "integral"), (264, "integral")],
        digest: "91f3ccf8dec8fd1fdd2748d80bf3f4d885b5c214d4b1df18c92bf83d2559ea9f",
    },
    Spec {
        tag: 't',
        sizes: (272, 32),
        moves: &[(30, 38, LOWER), (106, 114, UPPER), (228, 232, b"0x")],
        calls: &[(24, "display"), (246, "integral")],
        digest: "60c02adcbb304acce761b7e5466f0253200bc00449024a398a3790e20ac8f702",
    },
    Spec {
        tag: 'u',
        sizes: (16, 0),
        moves: &[(2, 6, b"()")],
        calls: &[(12, "pad")],
        digest: "c8e00e742060d6857b193d98656460e57c71a9e52d508a37207403798919c7d2",
    },
];
/// Target roles, normalized identities and exact code and frame sizes in bytes.
const TARGETS: [(&str, &str, (u32, u32)); 3] = [
    ("pad", "_RNvMsb_NtCs_4core3fmtNtB5_9Formatter3pad", (460, 40)),
    (
        "integral",
        "_RNvMsb_NtCs_4core3fmtNtB5_9Formatter17pad_integral_slow",
        (488, 64),
    ),
    (
        "display",
        "_RNvXs3_NtNtNtCs_4core3fmt3num3imptNtB9_7Display3fmt",
        (190, 32),
    ),
];

/// Return whether a normalized `identity` names a reviewed branch target.
///
/// A formatter overlapping a second executable symbol lacks a unique instruction range. See
/// [`executable_mapping`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/tests/code.rs).
pub(super) fn target(identity: &str) -> bool { TARGETS.iter().any(|entry| entry.1 == identity) }

/// Return the only recipe and `owners` combinations requiring the extra fingerprint.
/// `backend`, `bench` and `traced` must come from the captured build options.
///
/// Each combination of transport, benchmark and tracing flags selects the exact reviewed issuer shapes. See
/// [`fingerprint_recipes`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/tests/code.rs).
pub(super) fn required(
    backend: &str,
    bench: bool,
    traced: bool,
    owners: &str,
) -> bool {
    matches!(
        (backend, bench, traced, owners),
        ("local", false, _, "dddc")
            // Frozen traced Demo on Windows retained the unit body in dashboard-core.
            // Verify every instruction, frame, literal and issuer before admitting it.
            | ("local", false, true, "pppc")
            | ("longan-rx12", false, true, "dddc")
            | ("ble-obd", _, true, "dddc")
            | ("ble-obd", false, true, "popp" | "pppc")
            | ("ble-obd", true, true, "dodd")
    )
}

/// Borrow one mutable instruction at byte `offset` in the detached `body`.
/// Return the four bytes to normalize in the private copy.
///
/// A changed literal or branch target in a relocated formatter must fail the fingerprint. See
/// [`formatter_relocations`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/tests/code.rs).
///
/// # Errors
/// Reject a missing or partial four-byte instruction.
fn instruction(
    body: &mut [u8],
    offset: usize,
) -> Result<&mut [u8; 4], String> {
    body.get_mut(offset..)
        .and_then(<[u8]>::first_chunk_mut)
        .ok_or_else(|| "truncated formatter instruction".into())
}

/// Validate a MOVW/MOVT pair at `lower` and `upper` in `body`. Preserve the register
/// in normalized bytes and return the full 32-bit literal address.
///
/// A changed literal or branch target in a relocated formatter must fail the fingerprint. See
/// [`formatter_relocations`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/tests/code.rs).
///
/// # Errors
/// Fail on truncated, wrong-opcode or mismatched-register moves.
fn moves(
    body: &mut [u8],
    lower: usize,
    upper: usize,
) -> Result<u32, String> {
    let [_, _, _, last] = *instruction(body, lower)?;
    let register = u16::from(last & 15) << 8_u32;
    let mut address = 0_u32;
    for (offset, opcode, shift) in [(lower, 0xF240_u16, 0_u32), (upper, 0xF2C0_u16, 16_u32)] {
        let slot = instruction(body, offset)?;
        let [low, high, next, final_byte] = *slot;
        let first = u16::from_le_bytes([low, high]);
        let second = u16::from_le_bytes([next, final_byte]);
        if first & 0xFBF0 != opcode || second & 0x8F00 != register {
            return Err(format!("unknown-move@{offset}"));
        }
        let immediate =
            ((first & 15) << 12_u32) | ((first & 0x400) << 1_u32) | ((second & 0x7000) >> 4_u32) | (second & 255);
        address |= u32::from(immediate) << shift;
        *slot = ((u32::from(register) << 16_u32) | u32::from(opcode)).to_le_bytes();
    }
    Ok(address)
}

/// Verify `raw` at `address` matches `spec` and calls `targets`. When `literals` are
/// supplied, require all references inside their mapped bytes and the reviewed digest.
/// Return only fixed-field diagnostic evidence.
///
/// A changed literal or branch target in a relocated formatter must fail the fingerprint. See
/// [`formatter_relocations`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/tests/code.rs).
///
/// # Errors
/// Reject wrong sizes, instructions, branches, references or formatting failures.
pub(super) fn fingerprint(
    spec: &Spec,
    address: u32,
    raw: &[u8],
    targets: &BTreeMap<&str, u32>,
    literals: Option<(u32, &[u8])>,
) -> Result<String, String> {
    if usize::try_from(spec.sizes.0) != Ok(raw.len()) {
        return Err("wrong formatter extent".into());
    }
    let mut body = raw.to_vec();
    let mut detail = format!(
        "{}@{address:08x}/{}/{} sha256={}",
        spec.tag,
        raw.len(),
        spec.sizes.1,
        sha(raw)
    );
    for &(lower, upper, expected) in spec.moves {
        let reference = moves(&mut body, lower, upper).map_err(|error| format!("{detail} {error}"))?;
        if let Some((base, data)) = literals {
            let offset = reference
                .checked_sub(base)
                .and_then(|value| usize::try_from(value).ok())
                .ok_or("formatter reference precedes constants")?;
            if data.get(offset..).and_then(|tail| tail.get(..expected.len())) != Some(expected) {
                return Err(format!("changed formatter reference {}", spec.tag));
            }
        }
    }
    for &(offset, role) in spec.calls {
        let destination = *targets
            .get(role)
            .ok_or_else(|| format!("{detail} unknown-target@{offset}"))?;
        let opcode = if role == "integral" { 0xF800_u16 } else { 0xB800_u16 };
        let expected = owner::branch(
            address,
            destination,
            u32::try_from(offset).map_err(|error| error.to_string())?,
            opcode,
        )?;
        let slot = instruction(&mut body, offset)?;
        if *slot != expected {
            return Err(format!("{detail} unknown-branch@{offset}"));
        }
        *slot = ((u32::from(opcode) << 16_u32) | 0xF000).to_le_bytes();
        write!(detail, " +{offset}->{role}@{destination:08x}").map_err(|error| error.to_string())?;
    }
    let digest = sha(&body);
    if literals.is_some() && digest != spec.digest {
        return Err(format!("changed formatter instructions {}", spec.tag));
    }
    write!(detail, " normalized={digest}").map_err(|error| error.to_string())?;
    Ok(detail)
}

/// Match `primitives` in `scope` against the known call targets. `enforce`
/// requires complete call-frame and literal evidence. Return bounded details.
///
/// Missing executable storage fails verification, and an unrelated fork cannot request the public diagnostic
/// detail. See
/// [`formatter_evidence_and_diagnostic_scope`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/tests/code.rs).
///
/// # Errors
/// Reject ambiguous symbols or bad mappings. Enforced admission also rejects
/// unknown lifetimes, lengths, instructions, destinations and referenced data.
pub(super) fn verify(
    scope: &Scope<'_>,
    primitives: &BTreeMap<char, &str>,
    enforce: bool,
) -> Result<String, String> {
    owner::text(scope, enforce)?;
    let literals = if enforce {
        let data = owner::mapped(scope, ".rodata", 0x32, 4)?;
        Some((data.address, scope.elf.section_bytes(".rodata")?))
    } else {
        None
    };
    let core = pattern("Cs[A-Za-z0-9]+_4core")?;
    let ids: BTreeSet<_> = primitives
        .values()
        .filter_map(|name| core.find(name).map(|id| id.as_str()))
        .collect();
    let mut targets = BTreeMap::new();
    for body in scope.elf.functions() {
        let normalized = scope.normal(&body.name);
        for (role, identity, sizes) in TARGETS {
            if identity != normalized {
                continue;
            }
            if body.value & 1 == 0 || targets.insert(role, body.value & !1).is_some() {
                return Err("ambiguous formatter diagnostic target".into());
            }
            if enforce {
                let id = ids
                    .first()
                    .filter(|_| ids.len() == 1)
                    .ok_or("ambiguous formatter target issuer")?;
                if body.name != identity.replace("Cs_4core", id) {
                    return Err("formatter call target changed".into());
                }
                scope.boundary(&body.name, sizes)?;
            }
        }
    }
    let mut detail = String::new();
    for spec in &SPECS {
        let name = primitives.get(&spec.tag).ok_or("missing formatter fingerprints")?;
        let address = scope.elf.function(name)?.value & !1;
        let raw = scope.elf.function_bytes(name)?;
        match fingerprint(spec, address, raw, &targets, literals) {
            Ok(item) => {
                detail.push('\n');
                detail.push_str(&item);
            }
            Err(error) if !enforce => {
                detail.push('\n');
                detail.push_str(&error);
            }
            Err(error) => {
                let message = format!("unreviewed formatter {}", spec.tag);
                return Err(if public_workflow() {
                    format!("{message} {error}")
                } else {
                    message
                });
            }
        }
    }
    Ok(detail)
}

/// Permit extra code fingerprints only in the public Linux workflow.
/// Return true when building for the reviewed platform.
///
/// Missing executable storage fails verification, and an unrelated fork cannot request the public diagnostic
/// detail. See
/// [`formatter_evidence_and_diagnostic_scope`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/tests/code.rs).
pub(super) fn public_workflow() -> bool {
    let repo = "jpiechowka/pico2-ea888.3-car-dashboard";
    env::var("GITHUB_ACTIONS").as_deref() == Ok("true")
        && env::var("RUNNER_OS").as_deref() == Ok("Linux")
        && env::var("GITHUB_REPOSITORY").as_deref() == Ok(repo)
        && env::var("GITHUB_WORKFLOW_REF")
            .is_ok_and(|value| value.starts_with(&format!("{repo}/.github/workflows/ci.yml@")))
}
