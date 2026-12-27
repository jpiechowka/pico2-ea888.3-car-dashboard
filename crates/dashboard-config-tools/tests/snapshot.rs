#![feature(
    marked_unchecked_type_aliases,
    multiple_supertrait_upcastable,
    must_not_suspend,
    non_exhaustive_omitted_patterns_lint,
    strict_provenance_lints,
    supertrait_item_shadowing,
    unqualified_local_imports
)]
#![cfg_attr(doc, feature(rustdoc_missing_doc_code_examples))]
#![cfg_attr(doc, deny(rustdoc::missing_doc_code_examples))]
#![doc(test(attr(deny(warnings))))]
#![deny(clippy::print_stderr, clippy::print_stdout, unsafe_code)]
//! Snapshot identity, format migration, read bounds and CLI publication regressions.

use std::ffi::OsStr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use dashboard_config::*;
use dashboard_config_tools::*;

/// Exact read limits include empty/zero and maximal `usize` without sentinel overflow.
#[test]
fn bounded_read_handles_zero_exact_over_limit_and_maximum_limit() {
    let temp = Temp::new();
    let file = temp.0.join("bounded.bin");
    std::fs::write(&file, []).unwrap();
    assert!(read_bounded(&file, 0).unwrap().is_empty());
    assert!(read_bounded(&file, usize::MAX).unwrap().is_empty());
    std::fs::write(&file, b"a").unwrap();
    assert!(matches!(read_bounded(&file, 0), Err(Error::TooLarge)));
    assert_eq!(read_bounded(&file, 1).unwrap(), b"a");
    assert_eq!(read_bounded(&file, usize::MAX).unwrap(), b"a");
    std::fs::write(&file, b"ab").unwrap();
    assert!(matches!(read_bounded(&file, 1), Err(Error::TooLarge)));
    assert!(matches!(read_bounded(&temp.0, 1), Err(Error::Path)));
}

/// Owned temporary test directory; drop removes only its checked test-prefixed tree.
struct Temp(
    /// Absolute directory path reserved for this process/test sequence.
    PathBuf,
);

/// Unicode output replacement and compile-in-place preserve valid bytes and leave no sibling.
#[test]
fn cli_replaces_unicode_output_and_compiles_in_place() {
    let temp = Temp::new();
    let output = temp.0.join("réglages de voiture.eav");
    std::fs::write(&output, b"old").unwrap();
    let exe = env!("CARGO_BIN_EXE_dashboard-config");
    assert!(
        std::process::Command::new(exe)
            .arg("default")
            .arg(&output)
            .status()
            .unwrap()
            .success()
    );
    let original = std::fs::read(&output).unwrap();
    assert_eq!(
        decode(&original).unwrap().config(),
        &default_config(),
        "default CLI output"
    );
    assert!(
        std::process::Command::new(exe)
            .arg("compile")
            .arg(&output)
            .arg(&output)
            .status()
            .unwrap()
            .success()
    );
    assert_eq!(std::fs::read(&output).unwrap(), original);
    assert_eq!(std::fs::read_dir(&temp.0).unwrap().count(), 1);
    assert!(
        !std::process::Command::new(exe)
            .arg("default")
            .arg(&temp.0)
            .status()
            .unwrap()
            .success()
    );
    assert_eq!(std::fs::read(&output).unwrap(), original);
}

/// Preparing a v1 snapshot emits the current schema while preserving default semantics.
#[test]
fn old_binary_input_is_compiled_to_current_firmware_schema() {
    let temp = Temp::new();
    let file = temp.0.join("old.eav");
    std::fs::write(
        &file,
        include_bytes!("../../dashboard-config/tests/fixtures/v1-default.eav"),
    )
    .unwrap();
    let prepared = prepare(Some(file.as_os_str()), &temp.0).unwrap();
    assert_eq!(prepared.bytes()[4], VERSION as u8);
    assert_eq!(decode(prepared.bytes()).unwrap().config(), &default_config());
}
impl Temp {
    /// Return an exclusively created process/sequence directory; panic on fixture I/O failure.
    fn new() -> Self {
        /// Per-process uniqueness for concurrently running test fixtures.
        static SEQUENCE: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "dashboard-config-{}-{}",
            std::process::id(),
            SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Temp {
    /// Remove the owned tree after checking its temp-root/prefix; panic if cleanup fails.
    fn drop(&mut self) {
        assert!(self.0.starts_with(std::env::temp_dir()));
        assert!(
            self.0
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("dashboard-config-")
        );
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}

/// Absence selects defaults; explicit invalid paths/bytes or Cargo line injection never do.
#[test]
fn absent_selection_is_default_but_explicit_empty_missing_and_invalid_fail() {
    let temp = Temp::new();
    let default = prepare(None, &temp.0).unwrap();
    assert!(default.source().is_none());
    assert_eq!(decode(default.bytes()).unwrap().config(), &default_config());
    assert!(prepare(Some(OsStr::new("")), &temp.0).is_err());
    assert!(prepare(Some(OsStr::new("missing.eav")), &temp.0).is_err());
    assert!(prepare(Some(temp.0.as_os_str()), &temp.0).is_err());
    for bytes in [vec![], b"broken".to_vec(), vec![0; MAX_FILE_BYTES + 1]] {
        std::fs::write(temp.0.join("invalid.eav"), bytes).unwrap();
        assert!(prepare(Some(OsStr::new("invalid.eav")), &temp.0).is_err());
    }
    assert!(prepare(Some(OsStr::new("bad\ncargo:rustc-env=X=1")), &temp.0).is_err());
}

/// Publication uses frozen validated bytes; changing the input later changes only a new preparation.
#[test]
fn build_copies_the_validated_snapshot_even_if_source_changes_after_read() {
    let temp = Temp::new();
    let original = prepare(None, &temp.0).unwrap();
    let selected = temp.0.join("selected.eav");
    std::fs::write(&selected, original.bytes()).unwrap();
    let prepared = prepare(Some(OsStr::new("selected.eav")), &temp.0).unwrap();
    assert_eq!(
        format!("{prepared:?}"),
        format!(
            "Prepared {{ from_file: true, encoded_bytes: {}, .. }}",
            prepared.bytes().len()
        ),
        "snapshot diagnostics omit file paths and payloads"
    );
    assert_eq!(prepared.source().unwrap(), selected);
    assert_eq!(prepared.sha256_hex(), original.sha256_hex());
    std::fs::write(&selected, b"invalid replacement").unwrap();
    let out = temp.0.join("out");
    std::fs::create_dir(&out).unwrap();
    prepared.write_to(&out).unwrap();
    assert_eq!(std::fs::read(out.join("dashboard.eav")).unwrap(), original.bytes());
    assert!(prepare(Some(selected.as_os_str()), &temp.0).is_err());
    let mut changed = default_config();
    changed.views[0].name = "Track".try_into().unwrap();
    let mut bytes = [0; MAX_FILE_BYTES];
    std::fs::write(&selected, encode(&validate(changed).unwrap(), &mut bytes).unwrap()).unwrap();
    let changed = prepare(Some(selected.as_os_str()), &temp.0).unwrap();
    assert_ne!(changed.sha256_hex(), prepared.sha256_hex());
    assert_eq!(decode(changed.bytes()).unwrap().config().views[0].name, "Track");
}

/// Empty and ASCII abc SHA-256 fixtures catch fingerprint algorithm/hex drift.
#[test]
fn sha256_snapshot_fingerprint_matches_independent_known_answer() {
    assert_eq!(
        sha256_hex(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_eq!(
        sha256_hex(b""),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
}

/// CLI migrates supported legacy JSON/binaries and preserves output on invalid/missing input.
#[test]
fn cli_roundtrip_rejects_bad_input_without_replacing_output() {
    use std::process::Command;
    let temp = Temp::new();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_dashboard-config"))
            .current_dir(&temp.0)
            .args(args)
            .output()
            .unwrap()
    };
    published_snapshot(run(&["default", "editable.json"]), &temp.0.join("editable.json"));
    published_snapshot(
        run(&["compile", "editable.json", "runtime.eav"]),
        &temp.0.join("runtime.eav"),
    );
    for (name, fixture) in [
        (
            "v6.json",
            include_bytes!("../../dashboard-config/tests/fixtures/v6-default.json").as_slice(),
        ),
        (
            "v6.eav",
            include_bytes!("../../dashboard-config/tests/fixtures/v6-default.eav").as_slice(),
        ),
        (
            "v6-mixed.json",
            include_bytes!("../../dashboard-config/tests/fixtures/v6-mixed.json").as_slice(),
        ),
        (
            "v6-mixed.eav",
            include_bytes!("../../dashboard-config/tests/fixtures/v6-mixed.eav").as_slice(),
        ),
        (
            "v1.json",
            include_bytes!("../../dashboard-config/tests/fixtures/v1-default.json").as_slice(),
        ),
        (
            "v2.json",
            include_bytes!("../../dashboard-config/tests/fixtures/v2-default.json").as_slice(),
        ),
        (
            "v3.json",
            include_bytes!("../../dashboard-config/tests/fixtures/v3-default.json").as_slice(),
        ),
        (
            "v4.json",
            include_bytes!("../../dashboard-config/tests/fixtures/v4-default.json").as_slice(),
        ),
        (
            "v5.json",
            include_bytes!("../../dashboard-config/tests/fixtures/v5-default.json").as_slice(),
        ),
        (
            "v4.eav",
            include_bytes!("../../dashboard-config/tests/fixtures/v4-default.eav").as_slice(),
        ),
        (
            "v5.eav",
            include_bytes!("../../dashboard-config/tests/fixtures/v5-default.eav").as_slice(),
        ),
        (
            "v3.eav",
            include_bytes!("../../dashboard-config/tests/fixtures/v3-default.eav").as_slice(),
        ),
        (
            "v1.eav",
            include_bytes!("../../dashboard-config/tests/fixtures/v1-default.eav").as_slice(),
        ),
        (
            "v2.eav",
            include_bytes!("../../dashboard-config/tests/fixtures/v2-default.eav").as_slice(),
        ),
    ] {
        std::fs::write(temp.0.join(name), fixture).unwrap();
        let inspection = cli_success(run(&["inspect", name]), name);
        let output = run(&["compile", name, "migrated.eav"]);
        assert!(
            output.status.success(),
            "{name}: {:?} {}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        );
        let migrated = cli_success(run(&["inspect", "migrated.eav"]), name);
        assert_eq!(
            inspection.stdout, migrated.stdout,
            "migration changed the inspection for {name}"
        );
        let expected = if name.starts_with("v6-mixed") {
            decode(include_bytes!("../../dashboard-config/tests/fixtures/v6-mixed.eav"))
                .unwrap()
                .config()
                .clone()
        } else {
            default_config()
        };
        assert_eq!(
            decode(&std::fs::read(temp.0.join("migrated.eav")).unwrap())
                .unwrap()
                .config(),
            &expected
        );
    }
    let bytes = std::fs::read(temp.0.join("runtime.eav")).unwrap();
    assert_eq!(decode(&bytes).unwrap().config(), &default_config());
    let inspected = cli_success(run(&["inspect", "runtime.eav"]), "inspect current binary");
    assert!(
        String::from_utf8_lossy(&inspected.stdout).contains(&sha256_hex(&bytes)),
        "inspection must identify the exact current binary"
    );
    std::fs::write(temp.0.join("editable.json"), b"{\"unknown\":1}").unwrap();
    cli_failure(run(&["compile", "editable.json", "runtime.eav"]));
    assert_eq!(std::fs::read(temp.0.join("runtime.eav")).unwrap(), bytes);
    cli_failure(run(&["compile", "missing.json", "runtime.eav"]));
    cli_failure(run(&["unexpected"]));
}

/// Legacy migration and nondefault advanced globals survive the ordinary binary snapshot path.
#[test]
fn v3_input_and_complete_v4_globals_use_ordinary_prepare_and_compile() {
    let temp = Temp::new();
    let file = temp.0.join("v3.eav");
    std::fs::write(
        &file,
        include_bytes!("../../dashboard-config/tests/fixtures/v3-default.eav"),
    )
    .unwrap();
    let legacy = prepare(Some(file.as_os_str()), &temp.0).unwrap();
    assert_eq!(decode(legacy.bytes()).unwrap().config(), &default_config());
    let mut c = default_config();
    c.reduced_motion = true;
    c.history_seconds = [900; 8];
    c.led.normal.kind = LedPatternKind::Breathe;
    c.widgets[0].advanced.smoothing_ms = 5000;
    let expected = validate(c).unwrap();
    let bytes = compile(&expected).unwrap();
    let file = temp.0.join("v4.eav");
    std::fs::write(&file, &bytes).unwrap();
    let prepared = prepare(Some(file.as_os_str()), &temp.0).unwrap();
    assert_eq!(prepared.bytes(), bytes);
    assert_eq!(decode(prepared.bytes()).unwrap(), expected);
}

/// Hex encoding covers all byte values, zero padding and the empty-input boundary.
#[test]
fn byte_encoding_is_lowercase_zero_padded_and_roundtrips_every_byte() {
    let bytes = (0..=255u8).collect::<Vec<_>>();
    let text = hex_bytes(&bytes);
    assert_eq!(text.len(), 512);
    assert!(text.starts_with("000102030405060708090a0b0c0d0e0f"));
    let decoded = text
        .as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(decoded, bytes);
    assert_eq!(hex_bytes(&[]), "");
}

/// Return successful CLI `output`; panic with `operation` and stderr on a rejected command.
fn cli_success(
    output: std::process::Output,
    operation: &str,
) -> std::process::Output {
    assert!(
        output.status.success(),
        "{operation}: {:?}\nstderr: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

/// Verify that successful CLI `output` identifies exactly what was published at `path`.
///
/// # Panics
///
/// Panics if the command failed, the file is unreadable or the byte count or digest differs.
fn published_snapshot(
    output: std::process::Output,
    path: &std::path::Path,
) {
    let publication = cli_success(output, "write snapshot");
    let bytes = std::fs::read(path).unwrap();
    assert_eq!(
        String::from_utf8_lossy(&publication.stdout).trim_end(),
        format!("{} bytes; SHA-256 {}", bytes.len(), sha256_hex(&bytes)),
        "the receipt must describe the published file"
    );
}

/// Require `output` to carry ordinary exit code 1 and a nonempty rejection diagnostic.
fn cli_failure(output: std::process::Output) {
    assert_eq!(
        output.status.code(),
        Some(1),
        "expected ordinary CLI rejection: {:?}\nstderr: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!output.stderr.is_empty(), "CLI rejection lacked diagnostics");
}

/// Maximum views/widgets survive inspect/compile; invalid peers, CRC and excess bytes fail safely.
#[test]
fn cli_inspects_maximum_capacity_and_rejects_invalid_input_without_aborting() {
    let temp = Temp::new();
    let run = |args: &[&str]| {
        std::process::Command::new(env!("CARGO_BIN_EXE_dashboard-config"))
            .current_dir(&temp.0)
            .args(args)
            .output()
            .unwrap()
    };
    let mut config = default_config();
    let template = config.widgets.clone();
    for view in 2..=MAX_VIEWS as u8 {
        config
            .views
            .push(View {
                id: view,
                name: "Maximum".try_into().unwrap(),
                orientation: None,
            })
            .unwrap();
        for widget in &template {
            let mut widget = widget.clone();
            widget.view = view;
            widget.id = config.widgets.len() as u16 + 1;
            config.widgets.push(widget).unwrap();
        }
    }
    assert_eq!(config.widgets.len(), MAX_WIDGETS);
    config.ble.enabled = true;
    config.ble.profile = BleProfile::ObdLinkCx;
    config.ble.peer = BlePeer {
        address: [0xC1, 2, 3, 4, 5, 6],
        kind: BleAddressKind::RandomStatic,
    };
    config.ble.response_timeout_ms = BLE_RESPONSE_TIMEOUT_MAX_MS;
    let validated = validate(config.clone()).unwrap();
    std::fs::write(temp.0.join("maximum.json"), to_json(&validated).unwrap()).unwrap();
    published_snapshot(
        run(&["compile", "maximum.json", "maximum.eav"]),
        &temp.0.join("maximum.eav"),
    );
    let expected = std::fs::read(temp.0.join("maximum.eav")).unwrap();
    assert_eq!(decode(&expected).unwrap().config(), &config);
    for input in ["maximum.json", "maximum.eav"] {
        let output = cli_success(run(&["inspect", input]), input);
        let text = String::from_utf8(output.stdout).unwrap();
        let (summary, json) = text.split_once('\n').unwrap();
        assert!(summary.starts_with("8 views; 64 widgets;"), "{summary}");
        assert_eq!(from_json_bytes(json.as_bytes()).unwrap().config(), &config);
    }
    config.ble.peer.address = [0; 6];
    std::fs::write(temp.0.join("invalid.json"), serde_json::to_vec(&config).unwrap()).unwrap();
    let mut corrupt = expected.clone();
    *corrupt.last_mut().unwrap() ^= 1;
    for (name, bytes) in [("invalid.eav", corrupt), ("oversize.eav", vec![0; MAX_FILE_BYTES + 1])] {
        std::fs::write(temp.0.join(name), bytes).unwrap();
        cli_failure(run(&["inspect", name]));
        cli_failure(run(&["compile", name, "maximum.eav"]));
        assert_eq!(std::fs::read(temp.0.join("maximum.eav")).unwrap(), expected);
    }
    cli_failure(run(&["inspect", "invalid.json"]));
    cli_failure(run(&["compile", "invalid.json", "maximum.eav"]));
    assert_eq!(std::fs::read(temp.0.join("maximum.eav")).unwrap(), expected);
}
