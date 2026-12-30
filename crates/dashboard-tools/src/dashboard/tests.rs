//! Capture selection, publication, drift and typed Cargo output regressions.
use alloc::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::path::Path;

use dashboard_config_tools::{build_options, clocks};
use serde_json::{Value, json};
use tempfile::tempdir;

use super::{ARM, Attempt, Project, cargo, clean, external, inputs, snapshot};
use crate::checks::{Checked as _, check, check_eq};
use crate::image::Elf;
use crate::source_context::{PATHS, SourceContext};
use crate::{build_tools, practical, sha};

/// Return a mismatch on a bad default, selector or duplicate argument.
///
/// # Errors
/// Return unexpected selection or validation errors.
#[test]
fn selectors() -> Result<(), String> {
    let request = inputs::parse(&["local".into()])?;
    check_eq!(request.name, "local");
    check!(request.options.benchmark);
    check!(request.options.features.iter().any(|name| name == "ble-obd"));
    for bad in ["..", "con", "./x", "x/y", "", "--help"] {
        check!(inputs::parse(&[bad.into()]).is_err());
    }
    for args in [
        "x --features demo",
        "x --features ble-obd,demo --firmware",
        "x --startup-asset file",
        "x --firmware --firmware",
        "x --options-json {} --features demo",
        "x --features cpu280-spi70-1v30 --firmware",
        "x --image-gate experimental-full",
        "x --optimization --features demo",
        "x --expert --spi-hz 5000000",
        "x --features demo,demo --firmware",
        "x --optimization 3 --optimization 2",
        "x --target arbitrary",
        "x --cpu-hz 5e7 --expert",
    ] {
        check!(inputs::parse(&args.split(' ').map(OsString::from).collect::<Vec<_>>()).is_err());
    }
    for feature in ["", "longan-rx12", "demo", "ble-obd"] {
        let accepted = inputs::parse(&["x", "--features", feature, "--firmware"].map(OsString::from))?;
        check_eq!(
            bool::from(accepted.options.legacy_longan_backend),
            feature == "longan-rx12"
        );
        check_eq!(
            bool::from(accepted.options.legacy_unavailable_backend),
            feature.is_empty()
        );
    }
    let raw = build_options::normalized_json(&build_options::build_options(&[])?)?;
    let encoded = String::from_utf8(raw).checked()?;
    let typed = inputs::parse(&["native", "--firmware", "--options-json", &encoded].map(OsString::from))?;
    check_eq!(typed.options.normalized, build_options::build_options(&[])?);
    let command = cargo::arguments(&typed, Path::new("dir with spaces"))?;
    check!(command.windows(2).any(|pair| pair == ["--target", ARM]));
    check!(
        command
            .windows(2)
            .any(|pair| pair == ["--target-dir", "dir with spaces"])
    );
    check!(command.iter().any(|arg| arg == "--no-default-features"));
    Ok(())
}

/// Never inherit compiler, target, startup or clock state, even with empty values.
///
/// # Errors
/// Return a changed environment decision.
#[test]
fn inherited() -> Result<(), String> {
    for name in [
        "DASHBOARD_CPU_HZ",
        "DASHBOARD_SPI_HZ",
        "DASHBOARD_VSEL_MV",
        "DASHBOARD_STARTUP_PROFILE",
        "DEFMT_LOG",
        "cargo_profile_release_strip",
        "CARGO_BUILD_TARGET",
        "CARGO_FEATURE_OTHER",
        "RUSTFLAGS",
        "RUSTC_WRAPPER",
        "RUSTDOCFLAGS",
        "CARGO_TARGET_DIR",
        "CARGO_ENCODED_RUSTFLAGS",
        "CARGO_INCREMENTAL",
    ] {
        check!(clean([name.into()]).is_err());
    }
    clean(["PATH".into(), "DASHBOARD_CONFIG".into()])
}

/// Reject nonempty or relocated private workspaces before a compiler can reuse their output.
///
/// # Errors
/// Return filesystem and isolation failures.
#[test]
fn private_target() -> Result<(), String> {
    // The platform temp root may itself exceed MSVC's supported input length.
    let staging = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target");
    fs::create_dir_all(&staging).checked()?;
    let temp = tempfile::tempdir_in(staging).checked()?;
    let root = external(temp.path())?;
    let source = root.join("source");
    let scratch = root.join("b");
    let out = source.join("firmware/target/bench-captures/native");
    let request = inputs::parse(&["native", "--native-scratch"].map(OsString::from))?;
    check!(inputs::target(&source, &out, &request).is_err());
    fs::create_dir_all(&scratch).checked()?;
    check!(inputs::target(&source, &out.with_file_name("other"), &request).is_err());
    check!(inputs::target(&root, &out, &request).is_err());
    check_eq!(inputs::target(&source, &out, &request)?, scratch.join("f"));
    check!(inputs::target(&source, &out, &request).is_err());
    check!(external(&scratch.join("missing")).is_err());
    temp.close().checked()
}

/// Preserve original schema bytes through canonical upgrade and check bounded startup inputs.
///
/// # Errors
/// Return any fixture read, identity or rejection mismatch.
#[test]
fn migration() -> Result<(), String> {
    let temp = tempdir().checked()?;
    let firmware = temp.path();
    let dir = firmware.join("pico2");
    fs::create_dir_all(&dir).checked()?;
    let legacy = include_bytes!("../../../dashboard-config/tests/fixtures/v1-default.eav");
    fs::write(dir.join("old.eav"), legacy).checked()?;
    let mut request = inputs::parse(&["a", "--dashboard-config", "old.eav"].map(OsString::from))?;
    let migrated = Project::read(firmware, &request)?;
    let members = migrated.members();
    let startup = migrated.startup();
    check_eq!(
        startup.pointer("/startup_profile.bin/bytes").and_then(Value::as_u64),
        Some(16)
    );
    let env = migrated.variables(firmware)?;
    check!(!env.contains_key("DASHBOARD_STARTUP_ASSET"));
    check!(env.contains_key("DASHBOARD_CONFIG"));
    check_eq!(members.get("selected.eav").checked()?.as_slice(), legacy.as_slice());
    check!(migrated.eav != legacy.as_slice());
    check_eq!(members.get("normalized.eav"), Some(&migrated.eav));
    check_eq!(migrated.config().get("sha256"), Some(&Value::from(sha(legacy))));
    let profile = dir.join("test.easp");
    request.profile = Some(profile.as_os_str().to_owned());
    for bytes in [&[0; 15][..], &[0; 17], &[0; 16]] {
        fs::write(&profile, bytes).checked()?;
        check!(Project::read(firmware, &request).is_err());
    }
    fs::write(&profile, &migrated.profile).checked()?;
    check!(Project::read(firmware, &request)? == migrated);
    fs::write(
        dir.join("old.eav"),
        vec![0; dashboard_config::MAX_FILE_BYTES.saturating_add(1)],
    )
    .checked()?;
    check!(Project::read(firmware, &request).is_err());
    temp.close().checked()
}

/// Return newline-framed JSON for synthetic `records`, exactly as received on the compiler pipe.
fn messages(records: &[Value]) -> Vec<u8> {
    records
        .iter()
        .map(Value::to_string)
        .collect::<Vec<_>>()
        .join("\n")
        .into_bytes()
}

/// Accept exactly one successful owned binary, startup, configuration and clock profile, then mutate every producer.
///
/// # Errors
/// Return an unexpected selection, artifact mismatch or fixture error.
#[test]
fn generated() -> Result<(), String> {
    let temp = tempdir().checked()?;
    let root = external(temp.path())?;
    let target = root.join("build");
    let directory = target.join("out");
    let binary = target.join("pico2");
    let manifest = root.join("pico2/Cargo.toml");
    fs::create_dir_all(&directory).checked()?;
    fs::create_dir_all(root.join("pico2")).checked()?;
    fs::write(&binary, "ELF").checked()?;
    fs::write(&manifest, "[package]").checked()?;
    let mut request = inputs::parse(&["test"].map(OsString::from))?;
    request.config = None;
    let project = Project::read(&root, &request)?;
    let options = &request.options;
    let (source, metadata) = clocks::generate(
        options.normalized.requested.clock,
        &options.optimization,
        options.features.clone(),
    )?;
    let expected = [
        ("dashboard.eav", "DASHBOARD_CONFIG_SHA256", &project.eav),
        ("startup_profile.bin", "DASHBOARD_STARTUP_SHA256", &project.profile),
        ("startup_asset.bin", "DASHBOARD_STARTUP_ASSET_SHA256", &project.asset),
        ("clock_profile.rs", "DASHBOARD_CLOCK_SOURCE_SHA256", &source),
        ("clock_profile.json", "DASHBOARD_CLOCK_METADATA_SHA256", &metadata),
    ];
    let mut env = Vec::new();
    for (name, key, bytes) in expected {
        fs::write(directory.join(name), bytes).checked()?;
        env.push(json!([key, sha(bytes)]));
    }
    let producer = json!({"reason":"build-script-executed","package_id":"dashboard","env":env,"out_dir":directory});
    let executable = json!({"reason":"compiler-artifact","manifest_path":manifest,"package_id":"dashboard",
        "target":{"name":"pico2","kind":["bin"]},"profile":{"test":false},"executable":binary});
    let done = json!({"reason":"build-finished","success":true});
    let records = [producer.clone(), executable.clone(), done.clone()];
    let products = cargo::products(&messages(&records), &root, &target)?;
    let (_record, generated_source, generated_metadata) = products.verify_all(&project, options)?;
    check_eq!(generated_source, source);
    check_eq!(generated_metadata, metadata);
    for (name, _, bytes) in expected {
        fs::write(directory.join(name), b"stale").checked()?;
        check!(products.verify_all(&project, options).is_err());
        fs::write(directory.join(name), bytes).checked()?;
    }
    for bad in [
        vec![executable.clone(), done.clone()],
        vec![producer.clone(), executable.clone()],
        vec![producer.clone(), producer.clone(), executable.clone(), done.clone()],
        vec![producer.clone(), executable.clone(), executable.clone(), done.clone()],
        vec![done.clone(), producer.clone(), executable.clone()],
        vec![producer, executable, done.clone(), done],
    ] {
        check!(cargo::products(&messages(&bad), &root, &target).is_err());
    }
    for (pointer, value) in [
        ("/2/success", json!(1_u8)),
        ("/0/env", json!([["x", "one"], ["x", "two"]])),
        ("/0/env", json!([["key"]])),
        ("/0/out_dir", json!(root)),
        ("/1/executable", json!(manifest)),
        ("/1/profile/test", json!(0_u8)),
        ("/0/package_id", json!("different")),
        ("/1/target", json!(false)),
    ] {
        let mut bad = json!(records);
        *bad.pointer_mut(pointer).checked()? = value;
        check!(cargo::products(&messages(bad.as_array().checked()?), &root, &target).is_err());
    }
    let duplicate = String::from_utf8(messages(&records))
        .checked()?
        .replace("\"success\":true", "\"success\":false,\"success\":true");
    check!(cargo::products(duplicate.as_bytes(), &root, &target).is_err());
    temp.close().checked()
}

/// Check the actual input closure, including unselected firmware siblings, instruction data and HAL binaries.
///
/// # Errors
/// Return any absent path, size mismatch or unexpectedly reusable attempt.
#[test]
fn snapshot_boundaries() -> Result<(), String> {
    let root = external(Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").as_path())?;
    let before = snapshot(&root)?;
    for name in [
        "firmware/pico2/memory.x",
        "firmware/ble-probe/Cargo.toml",
        "firmware/ble-probe/build.rs",
        "firmware/ble-probe/src/main.rs",
        "firmware/pico2/src/main.rs",
        "firmware/pico2/src/view_config.rs",
        "crates/dashboard-tools/src/dashboard.rs",
        "crates/dashboard-helper-protocol/Cargo.toml",
        "firmware/.cargo/config.toml",
        "Cargo.lock",
    ] {
        check!(before.contains_key(name));
    }
    check!(before.keys().any(|name| {
        name.starts_with("firmware/vendor/")
            && Path::new(name)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("bin"))
    }));
    let dir = tempdir().checked()?;
    let first = build_tools::reserve(dir.path(), "reserved", "bench-captures")?;
    check!(first.is_dir());
    check!(build_tools::reserve(dir.path(), "reserved", "bench-captures").is_err());
    check!(build_tools::reserve(dir.path(), "escape", "../").is_err());
    dir.close().checked()
}

/// Keep the child's private byte evidence on a real nonzero exit.
///
/// # Errors
/// Return any unexpected success, malformed retained diagnostic or success receipt.
#[test]
fn compiler_failure() -> Result<(), String> {
    let temp = tempdir().checked()?;
    let root = temp.path();
    let args = ["rustc", "--definitely-not-a-valid-option"].map(str::to_owned);
    let status = cargo::execute(root, &args, &BTreeMap::new(), root);
    check!(status.err().is_some_and(|error| error.contains("Cargo failed")));
    check!(root.join("cargo-messages.jsonl").is_file());
    check!(!fs::read(root.join("cargo-stderr.log")).checked()?.is_empty());
    check!(!root.join("manifest.json").exists());
    temp.close().checked()
}

/// Return any admission of a partial local attempt, stale source tree or invalid child evidence.
///
/// # Errors
/// Return an unexpected selection, launch, digest or cleanup result.
#[test]
fn worktree_guard() -> Result<(), String> {
    let temp = tempdir().checked()?;
    let root = external(temp.path())?;
    let mut request = inputs::parse(&["local"].map(OsString::from))?;
    request.config = None;
    let project = Project::read(&root, &request)?;
    let mut attempt = Attempt {
        root: root.clone(),
        firmware: root.clone(),
        out: root.clone(),
        request,
        project,
        recipe: Vec::new(),
        sources: BTreeMap::new(),
        compiler: (String::new(), String::new()),
        settings: Value::Null,
    };
    check!(super::configuration(&root).is_err());
    check!(attempt.stable(&BTreeMap::new()).is_err());
    check!(attempt.variables()?.contains_key("RUSTC"));
    let elf = Elf {
        data: vec![0],
        sections: Vec::new(),
        segments: Vec::new(),
        symbols: Vec::new(),
    };
    check!(attempt.replay(&elf, b"{}", b"{}").is_err());
    check!(
        practical::check(
            &elf,
            &SourceContext::capture(&elf, "local", b"{}", &boot_sources())?,
            None
        )
        .is_err()
    );
    attempt.request.native = true;
    check!(super::build(attempt).is_err());
    check!(!root.join("manifest.json").exists());
    temp.close().checked()
}

/// Return the exact checkout boot modules keyed by the schema filenames.
fn boot_sources() -> BTreeMap<String, Vec<u8>> {
    PATHS
        .into_iter()
        .zip([
            include_bytes!("../../../../firmware/pico2/src/main.rs").to_vec(),
            include_bytes!("../../../../firmware/pico2/src/view_config.rs").to_vec(),
        ])
        .map(|(name, bytes)| (name.to_owned(), bytes))
        .collect()
}
