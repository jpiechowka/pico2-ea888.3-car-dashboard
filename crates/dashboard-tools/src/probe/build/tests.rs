//! Utility command, attempt, clock and conversion preflight regressions.
use std::ffi::OsString;
use std::fs;

use dashboard_config_tools::clocks::{CUSTOM_KEYS, generate, selection};

use super::{
    BINARY_FLAGS,
    OVERCLOCK,
    Request,
    TARGET,
    TOOLS,
    build_command,
    clocks,
    find_clock,
    parse,
    reserve,
    retain,
    valid_name,
};
use crate::checks::{Checked as _, check, check_eq};
use crate::sha;

/// A fresh request must identify exactly one known tool and require explicit consent for experimental clocks.
///
/// # Errors
/// Return an unexpected acceptance, wrong default or missing rejection.
#[test]
fn cli() -> Result<(), String> {
    let initial = ["attempt"].map(OsString::from);
    let default = parse(&initial)?;
    check_eq!(default.tool, "ble-probe");
    check_eq!(default.profile, "stock");
    check!(parse(&[]).is_err());
    for name in [
        "", "-first", "_first", "a.b", "a/b", "D:", "NUL", "lpt9", "con", "aux", "a ", "a\u{3A9}",
    ] {
        check!(!valid_name(name), "bad attempt name");
    }
    check!(valid_name(&"a".repeat(64)));
    check!(!valid_name(&"A".repeat(65)));
    for tool in [
        "unknown",
        "ngm",
        "NGM-collector",
        "ngm-collector ",
        "ngm-collector,ngm-identity",
    ] {
        check!(parse(&["one", "--tool", tool].map(OsString::from)).is_err());
    }
    for args in [
        &["name", "--tool"][..],
        &["name", "--profile"],
        &["name", "--tool", "ble-probe", "--tool", "ble-probe"],
        &["name", "--expert", "--expert"],
        &["name", "--profile", "stock", "--profile", "280-70", "--expert"],
        &["name", "--profile", "290-72", "--expert"],
        &["name", "--profile", "280-70"],
    ] {
        check!(parse(&args.iter().map(OsString::from).collect::<Vec<_>>()).is_err());
    }
    let consent = ["case", "--profile", "280-70", "--expert", "--tool", "ngm-collector"].map(OsString::from);
    let selected = parse(&consent)?;
    check_eq!(selected.profile, "280-70");
    check_eq!(selected.tool, "ngm-collector");
    Ok(())
}

/// Every binary retains its exact feature set and only the selected final image receives the inlining option.
///
/// # Errors
/// Return mismatched Cargo arguments or flags.
#[test]
fn command() -> Result<(), String> {
    for tool in TOOLS {
        for profile in ["stock", "280-70"] {
            let words = build_command(Request {
                tool,
                profile,
                name: "attempt",
            });
            let borrowed = words.iter().map(String::as_str).collect::<Vec<_>>();
            let (base, options) = borrowed.split_at_checked(10).checked()?;
            check_eq!(
                base,
                [
                    "cargo",
                    "rustc",
                    "--locked",
                    "--release",
                    "-p",
                    "dashboard-ble-probe",
                    "--bin",
                    tool,
                    "--target",
                    TARGET
                ]
            );
            let (features, flags) = options
                .split_at_checked(options.len().checked_sub(3).checked()?)
                .checked()?;
            check_eq!(flags, ["--", "-C", "llvm-args=--inline-threshold=100000"]);
            check_eq!(flags.get(1..).checked()?, BINARY_FLAGS);
            let expected = match (tool, profile) {
                ("ble-probe", "stock") => None,
                ("ble-probe", _) => Some(OVERCLOCK.to_owned()),
                (_, "stock") => Some(tool.to_owned()),
                _ => Some(format!("{tool},{OVERCLOCK}")),
            };
            if let Some(value) = expected {
                check_eq!(features, ["--features", value.as_str()]);
            } else {
                check!(features.is_empty());
            }
        }
    }
    Ok(())
}

/// An attempt directory is single-use, even after an unsuccessful or interrupted build.
///
/// # Errors
/// Return unexpected reuse, unsafe traversal or fixture errors.
#[test]
fn exclusive_attempt() -> Result<(), String> {
    let directory = tempfile::tempdir().checked()?;
    let first = reserve(directory.path(), "a-capture_1")?;
    check!(first.is_dir());
    check!(reserve(directory.path(), "a-capture_1").is_err());
    check!(reserve(directory.path(), "../other").is_err());
    check!(!directory.path().join("target/other").exists());
    directory.close().checked()
}

/// Long names cannot increase the path length of host linker inputs. Never replace a retained tree.
///
/// # Errors
/// Return an unsafe move, lost prior file or staging error.
#[test]
fn short_staging_preserves_long_attempt() -> Result<(), String> {
    let directory = tempfile::tempdir().checked()?;
    let firmware = directory.path().canonicalize().checked()?;
    let attempt = reserve(&firmware, &"a".repeat(64))?;
    let scratch = firmware.join("target");
    let stage = scratch.join("bp-first");
    let next = scratch.join("bp-next");
    let retained = attempt.join("build");
    fs::create_dir_all(&stage).checked()?;
    fs::create_dir_all(&next).checked()?;
    fs::write(stage.join("marker"), b"retained").checked()?;
    check!(retain(&scratch, &stage, &firmware.join("build")).is_err());
    retain(&scratch, &stage, &retained)?;
    check!(retain(&scratch, &next, &retained).is_err());
    check_eq!(fs::read(retained.join("marker")).checked()?, b"retained");
    check!(next.is_dir() && !stage.exists());
    directory.close().checked()
}

/// Handle both Cargo output layouts while rejecting absent or ambiguous clocks.
///
/// # Errors
/// Return incorrect path selection or fixture failure.
#[test]
fn clock_layouts() -> Result<(), String> {
    let directory = tempfile::tempdir().checked()?;
    let root = directory.path();
    let flat = root.join("dashboard-pico2-hash/out/clock_profile.json");
    let nested = root.join("dashboard-pico2/hash/out/clock_profile.json");
    for path in [&flat, &nested] {
        fs::create_dir_all(path.parent().checked()?).checked()?;
        fs::write(path, b"marker").checked()?;
        check_eq!(find_clock(root)?, *path);
        fs::remove_file(path).checked()?;
    }
    check!(find_clock(root).is_err());
    fs::write(&flat, b"first").checked()?;
    fs::write(&nested, b"second").checked()?;
    check!(find_clock(root).is_err());
    directory.close().checked()
}

/// Require the exact generated Rust and metadata bytes, even if a changed JSON file still looks equivalent.
///
/// # Errors
/// Return invalid rate, unexpected acceptance, shared generator or file failure.
#[test]
fn clock_identity() -> Result<(), String> {
    for (profile, features, cpu, spi) in [
        ("stock", Vec::new(), 150_000_000_u64, 37_500_000_u64),
        ("280-70", vec![OVERCLOCK.into()], 280_000_000, 70_000_000),
    ] {
        let directory = tempfile::tempdir().checked()?;
        let root = directory.path().join("build");
        fs::create_dir_all(&root).checked()?;
        let selected = selection(&features, &CUSTOM_KEYS.map(|_| None))?;
        let (source, mut metadata) = generate(selected, "3", features)?;
        let path = root.join("clock_profile.json");
        fs::write(&path, &metadata).checked()?;
        fs::write(path.with_extension("rs"), b"wrong").checked()?;
        check!(clocks(&root, profile, directory.path()).is_err());
        fs::write(path.with_extension("rs"), &source).checked()?;
        metadata.push(b' ');
        fs::write(&path, &metadata).checked()?;
        check!(clocks(&root, profile, directory.path()).is_err());
        check_eq!(metadata.pop(), Some(b' '));
        fs::write(&path, metadata).checked()?;
        let (actual, hash) = clocks(&root, profile, directory.path())?;
        check_eq!(hash, sha(&source));
        check_eq!(actual.pointer("/clock/actual_cpu_hz").checked()?.as_u64(), Some(cpu));
        check_eq!(actual.pointer("/clock/actual_spi_hz").checked()?.as_u64(), Some(spi));
        directory.close().checked()?;
    }
    Ok(())
}
