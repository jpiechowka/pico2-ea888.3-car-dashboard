//! Decode frozen verification jobs without running Cargo or reading workspace state.
use serde_json::{Value, json};

/// Exact set of fields in a release job. A partial job cannot fall back to a feature list.
const FIELDS: [&str; 13] = [
    "argv",
    "variant",
    "label",
    "action",
    "package",
    "images",
    "cwd",
    "env",
    "pool",
    "profile",
    "target",
    "expected",
    "extern_manifest",
];

/// Return whether `record` bears any job-specific fields.
///
/// A changed argument or feature breaks the job identity. See
/// [`source_context::tests::matrix_contract`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/source_context/tests.rs).
pub(super) fn job(record: &Value) -> bool { FIELDS.iter().any(|key| record.get(*key).is_some()) }

/// Return the release flags from `argv` only for the exact reviewed Cargo command.
///
/// A changed argument or feature breaks the job identity. See
/// [`source_context::tests::matrix_contract`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/source_context/tests.rs).
///
/// # Errors
/// Return a failure for a changed toolchain, package, target or release flag.
fn flags(argv: &Value) -> Result<&[Value], String> {
    let words = argv.as_array().ok_or("missing release argv")?;
    let (beginning, tail) = words.split_at_checked(10).ok_or("truncated release command")?;
    let (release, rest) = tail.split_last().ok_or("missing release flag")?;
    if release != "--release"
        || beginning
            != [
                "cargo",
                "+nightly-2026-12-27",
                "build",
                "--locked",
                "--keep-going",
                "--message-format=json",
                "-p",
                "dashboard-pico2",
                "--target",
                "thumbv8m.main-none-eabihf",
            ]
    {
        return Err("unreviewed dashboard build command".into());
    }
    Ok(rest)
}

/// Return whether `env` specifies the sole reviewed custom clock triplet.
///
/// A changed argument or feature breaks the job identity. See
/// [`source_context::tests::matrix_contract`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/source_context/tests.rs).
///
/// # Errors
/// Reject modified, partial and extra environment variables.
fn custom_clock(env: &Value) -> Result<bool, String> {
    let mut defaults =
        json!({"CARGO_PROFILE_RELEASE_STRIP":"none","RUSTDOCFLAGS":"-D warnings -C target-cpu=cortex-m33"});
    if env == &defaults {
        return Ok(false);
    }
    defaults.as_object_mut().ok_or("internal release environment")?.extend([
        ("DASHBOARD_CPU_HZ".into(), Value::from("50000000")),
        ("DASHBOARD_SPI_HZ".into(), Value::from("25000000")),
        ("DASHBOARD_VSEL_MV".into(), Value::from("1100")),
    ]);
    if env != &defaults {
        return Err("unreviewed dashboard matrix environment".into());
    }
    Ok(true)
}

/// Recover sorted effective feature names from `record` after matching `attempt`, job,
/// executable targets, variant, environment and arguments independently.
///
/// A changed argument or feature breaks the job identity. See
/// [`source_context::tests::matrix_contract`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/source_context/tests.rs).
///
/// # Errors
/// Return an error if independent fields disagree or a clock or feature is unknown.
pub(super) fn features<'job>(
    record: &'job Value,
    attempt: &str,
) -> Result<Vec<&'job str>, String> {
    let variant = record
        .get("variant")
        .and_then(Value::as_str)
        .ok_or("missing dashboard variant")?;
    let fields = record.as_object().ok_or("expected a release job")?;
    if !attempt
        .strip_prefix("matrix-")
        .is_some_and(|id| !id.is_empty() && !id.starts_with('0') && id.bytes().all(|byte| byte.is_ascii_digit()))
        || fields.len() != FIELDS.len()
        || !FIELDS.iter().all(|name| fields.contains_key(*name))
        || record.get("label")
            != Some(&Value::from(format!(
                "firmware/dashboard-pico2/thumbv8m.main-none-eabihf/{variant}/release/build"
            )))
        || record.get("images") != Some(&json!(["pico2"]))
        || record.get("expected") != Some(&json!(["firmware/pico2/src/lib.rs", "firmware/pico2/src/main.rs"]))
        || [
            ("action", "build"),
            ("cwd", "firmware"),
            ("package", "dashboard-pico2"),
            ("target", "thumbv8m.main-none-eabihf"),
            ("profile", "release"),
            ("pool", "build"),
            ("extern_manifest", ""),
        ]
        .iter()
        .any(|&(key, value)| record.get(key).and_then(Value::as_str) != Some(value))
    {
        return Err("invalid dashboard release job".into());
    }
    let flags = flags(record.get("argv").ok_or("missing release command")?)?;
    let (prefix, switches) = if let Some((first, rest)) = flags.split_first()
        && first == "--no-default-features"
    {
        ("no-default", rest)
    } else {
        ("default", flags)
    };
    let mut names: Vec<_> = if switches.is_empty() {
        Vec::new()
    } else if switches.len() == 2 && switches.first().is_some_and(|flag| flag == "--features") {
        switches
            .last()
            .and_then(Value::as_str)
            .ok_or("missing feature names")?
            .split(',')
            .take(17)
            .collect()
    } else {
        return Err("invalid matrix feature flags".into());
    };

    let custom = custom_clock(record.get("env").ok_or("missing release environment")?)?;
    let mut clock = custom;
    for &name in &names {
        match name {
            "ble-obd" | "demo" | "longan-rx12" | "frame-trace" | "te-trace" | "full-frame" | "serial-display"
            | "target-bench" => {}
            "cpu132-spi66-1v10" | "cpu140-spi70-1v10" | "cpu150-spi15-1v10" | "cpu150-spi62-1v10"
            | "cpu250-spi62-1v10" | "cpu280-spi70-1v30" | "cpu290-spi72-1v30" | "cpu300-spi75-1v30"
                if !clock =>
            {
                clock = true;
            }
            _ => return Err("unknown or conflicting matrix features".into()),
        }
    }
    let mut parts = vec![prefix];
    parts.extend_from_slice(&names);
    if custom {
        parts.push("custom");
    }
    if variant != parts.join("+") {
        return Err("matrix variant disagrees with command".into());
    }
    names.sort_unstable();
    Ok(names)
}
