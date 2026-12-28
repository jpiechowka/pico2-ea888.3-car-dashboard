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
#[cfg(test)]
#[path = "../../dashboard-config/tests/support/fixtures.rs"]
mod fixtures;
#[cfg(test)]
#[path = "../../dashboard-config/tests/support/mod.rs"]
pub mod support;

#[cfg(test)]
mod tests {
    //! Exercise bounded reads and immutable publication against isolated temporary directories.
    use core::error::Error as _;
    use core::str;
    use core::sync::atomic::{AtomicUsize, Ordering};
    use std::ffi::OsStr;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Output};
    use std::{env, fs, io, process};

    use dashboard_config::*;
    use dashboard_config_tools::*;

    use super::support::{Checked as _, check, check_eq};

    /// Return success when the wrapped OS diagnostic retains its normal display text.
    ///
    /// # Errors
    /// Return a fixture mismatch if a debug representation leaks into a CLI diagnostic.
    #[test]
    fn snapshot_io_errors_use_the_underlying_display() -> Result<(), String> {
        let cause = io::Error::other("asset unavailable");
        let wrapped = Error::from(cause);
        check_eq!(wrapped.to_string(), "configuration file: asset unavailable");
        check_eq!(wrapped.source().checked()?.to_string(), "asset unavailable");
        Ok(())
    }

    /// Exact read limits include empty/zero and maximal `usize` without sentinel overflow.
    #[test]
    /// # Errors
    ///
    /// Return the first fixture failure or violated comparison with its source location.
    fn bounded_read_handles_zero_exact_over_limit_and_maximum_limit() -> Result<(), String> {
        let temp = Temp::new()?;
        let file = temp.0.join("bounded.bin");
        fs::write(&file, []).checked()?;
        check!(read_bounded(&file, 0).checked()?.is_empty());
        check!(read_bounded(&file, usize::MAX).checked()?.is_empty());
        fs::write(&file, b"a").checked()?;
        check!(matches!(read_bounded(&file, 0), Err(Error::TooLarge)));
        check_eq!(read_bounded(&file, 1).checked()?, b"a");
        check_eq!(read_bounded(&file, usize::MAX).checked()?, b"a");
        fs::write(&file, b"ab").checked()?;
        check!(matches!(read_bounded(&file, 1), Err(Error::TooLarge)));
        check!(matches!(read_bounded(&temp.0, 1), Err(Error::Path)));
        Ok(())
    }

    /// Owned temporary test directory; drop removes only its checked test-prefixed tree.
    struct Temp(
        /// Absolute directory path reserved for this process/test sequence.
        PathBuf,
    );

    /// Unicode output replacement and compile-in-place preserve valid bytes and leave no sibling.
    #[test]
    /// # Errors
    ///
    /// Return the first fixture failure or violated comparison with its source location.
    fn cli_replaces_unicode_output_and_compiles_in_place() -> Result<(), String> {
        let temp = Temp::new()?;
        let output = temp.0.join("r\u{e9}glages de voiture.eav");
        fs::write(&output, b"old").checked()?;
        let exe = env!("CARGO_BIN_EXE_dashboard-config");
        check!(
            Command::new(exe)
                .arg("default")
                .arg(&output)
                .status()
                .checked()?
                .success()
        );
        let original = fs::read(&output).checked()?;
        check_eq!(
            decode(&original).checked()?.config(),
            &default_config(),
            "default CLI output"
        );
        check!(
            Command::new(exe)
                .arg("compile")
                .arg(&output)
                .arg(&output)
                .status()
                .checked()?
                .success()
        );
        check_eq!(fs::read(&output).checked()?, original);
        check_eq!(fs::read_dir(&temp.0).checked()?.count(), 1);
        check!(
            !Command::new(exe)
                .arg("default")
                .arg(&temp.0)
                .status()
                .checked()?
                .success()
        );
        check_eq!(fs::read(&output).checked()?, original);
        Ok(())
    }

    /// Preparing a v1 snapshot emits the current schema while preserving default semantics.
    #[test]
    /// # Errors
    ///
    /// Return the first fixture failure or violated comparison with its source location.
    fn old_binary_input_is_compiled_to_current_firmware_schema() -> Result<(), String> {
        let temp = Temp::new()?;
        let file = temp.0.join("old.eav");
        fs::write(
            &file,
            include_bytes!("../../dashboard-config/tests/fixtures/v1-default.eav"),
        )
        .checked()?;
        let prepared = prepare(Some(file.as_os_str()), &temp.0).checked()?;
        check_eq!(prepared.bytes().get(4).copied(), Some(u8::try_from(VERSION).checked()?));
        check_eq!(decode(prepared.bytes()).checked()?.config(), &default_config());
        Ok(())
    }
    impl Temp {
        /// Return an exclusively created process/sequence directory; return the reserved path.
        ///
        /// # Errors
        ///
        /// Report a collision or filesystem failure.
        fn new() -> Result<Self, String> {
            /// Per-process uniqueness for concurrently running test fixtures.
            static SEQUENCE: AtomicUsize = AtomicUsize::new(0);
            let path = env::temp_dir().join(format!(
                "dashboard-config-{}-{}",
                process::id(),
                SEQUENCE.fetch_add(1, Ordering::Relaxed)
            ));
            fs::DirBuilder::new().create(&path).checked()?;
            Ok(Self(path))
        }
    }
    impl Drop for Temp {
        /// Remove only the owned temporary directory after checking its root and prefix.
        ///
        /// # Panics
        ///
        /// Refuse unexpected paths and surface cleanup failures.
        fn drop(&mut self) {
            assert!(self.0.starts_with(env::temp_dir()), "temporary directory root");
            assert!(
                self.0
                    .file_name()
                    .and_then(OsStr::to_str)
                    .is_some_and(|name| name.starts_with("dashboard-config-")),
                "fixture prefix"
            );
            let removed = fs::remove_dir_all(&self.0);
            assert!(removed.is_ok(), "cleanup failed: {removed:?}");
        }
    }

    /// Absence selects defaults; explicit invalid paths/bytes or Cargo line injection never do.
    #[test]
    /// # Errors
    ///
    /// Return the first fixture failure or violated comparison with its source location.
    fn absent_selection_is_default_but_explicit_empty_missing_and_invalid_fail() -> Result<(), String> {
        let temp = Temp::new()?;
        let default = prepare(None, &temp.0).checked()?;
        check!(default.source().is_none());
        check_eq!(decode(default.bytes()).checked()?.config(), &default_config());
        check!(prepare(Some(OsStr::new("")), &temp.0).is_err());
        check!(prepare(Some(OsStr::new("missing.eav")), &temp.0).is_err());
        check!(prepare(Some(temp.0.as_os_str()), &temp.0).is_err());
        for bytes in [vec![], b"broken".to_vec(), vec![0; MAX_FILE_BYTES + 1]] {
            fs::write(temp.0.join("invalid.eav"), bytes).checked()?;
            check!(prepare(Some(OsStr::new("invalid.eav")), &temp.0).is_err());
        }
        check!(prepare(Some(OsStr::new("bad\ncargo:rustc-env=X=1")), &temp.0).is_err());
        Ok(())
    }

    /// Publication uses frozen validated bytes; changing the input later changes only a new preparation.
    #[test]
    /// # Errors
    ///
    /// Return the first fixture failure or violated comparison with its source location.
    fn build_copies_the_validated_snapshot_even_if_source_changes_after_read() -> Result<(), String> {
        let temp = Temp::new()?;
        let original = prepare(None, &temp.0).checked()?;
        let selected = temp.0.join("selected.eav");
        fs::write(&selected, original.bytes()).checked()?;
        let prepared = prepare(Some(OsStr::new("selected.eav")), &temp.0).checked()?;
        check_eq!(
            format!("{prepared:?}"),
            format!(
                "Prepared {{ from_file: true, encoded_bytes: {}, .. }}",
                prepared.bytes().len()
            ),
            "snapshot diagnostics omit file paths and payloads"
        );
        check_eq!(prepared.source().checked()?, selected);
        check_eq!(prepared.sha256_hex(), original.sha256_hex());
        fs::write(&selected, b"invalid replacement").checked()?;
        let out = temp.0.join("out");
        fs::DirBuilder::new().create(&out).checked()?;
        prepared.write_to(&out).checked()?;
        check_eq!(fs::read(out.join("dashboard.eav")).checked()?, original.bytes());
        check!(prepare(Some(selected.as_os_str()), &temp.0).is_err());
        let mut changed = default_config();
        changed.views.first_mut().checked()?.name = "Track".try_into().checked()?;
        let mut bytes = [0; MAX_FILE_BYTES];
        fs::write(&selected, encode(&validate(changed).checked()?, &mut bytes).checked()?).checked()?;
        let updated = prepare(Some(selected.as_os_str()), &temp.0).checked()?;
        check!(updated.sha256_hex() != prepared.sha256_hex());
        check_eq!(
            decode(updated.bytes())
                .checked()?
                .config()
                .views
                .first()
                .checked()?
                .name,
            "Track"
        );
        Ok(())
    }

    /// Empty and ASCII abc SHA-256 fixtures catch fingerprint algorithm/hex drift.
    #[test]
    /// # Errors
    ///
    /// Return the first fixture failure or violated comparison with its source location.
    fn sha256_snapshot_fingerprint_matches_independent_known_answer() -> Result<(), String> {
        check_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        check_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        Ok(())
    }

    /// Frozen binary and JSON inputs exercised by both inspection and compilation.
    const LEGACY_FILES: [(&str, &[u8]); 14] = [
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
    ];

    /// CLI migrates supported legacy JSON/binaries and preserves output on invalid/missing input.
    #[test]
    /// # Errors
    ///
    /// Return the first fixture failure or violated comparison with its source location.
    fn cli_roundtrip_rejects_bad_input_without_replacing_output() -> Result<(), String> {
        let temp = Temp::new()?;
        let run = |args: &[&str]| {
            Command::new(env!("CARGO_BIN_EXE_dashboard-config"))
                .current_dir(&temp.0)
                .args(args)
                .output()
                .checked()
        };
        published_snapshot(run(&["default", "editable.json"])?, &temp.0.join("editable.json"))?;
        published_snapshot(
            run(&["compile", "editable.json", "runtime.eav"])?,
            &temp.0.join("runtime.eav"),
        )?;
        for (name, fixture) in LEGACY_FILES {
            fs::write(temp.0.join(name), fixture).checked()?;
            let inspection = cli_success(run(&["inspect", name])?, name);
            let output = run(&["compile", name, "migrated.eav"])?;
            check!(
                output.status.success(),
                "{name}: {:?} {}",
                output.status,
                String::from_utf8_lossy(&output.stderr)
            );
            let migrated = cli_success(run(&["inspect", "migrated.eav"])?, name);
            check_eq!(
                inspection.stdout,
                migrated.stdout,
                "migration changed the inspection for {name}"
            );
            let expected = if name.starts_with("v6-mixed") {
                decode(include_bytes!("../../dashboard-config/tests/fixtures/v6-mixed.eav"))
                    .checked()?
                    .config()
                    .clone()
            } else {
                default_config()
            };
            check_eq!(
                decode(&fs::read(temp.0.join("migrated.eav")).checked()?)
                    .checked()?
                    .config(),
                &expected
            );
        }
        let bytes = fs::read(temp.0.join("runtime.eav")).checked()?;
        check_eq!(decode(&bytes).checked()?.config(), &default_config());
        let inspected = cli_success(run(&["inspect", "runtime.eav"])?, "inspect current binary");
        check!(
            String::from_utf8_lossy(&inspected.stdout).contains(&sha256_hex(&bytes)),
            "inspection must identify the exact current binary"
        );
        fs::write(temp.0.join("editable.json"), b"{\"unknown\":1}").checked()?;
        cli_failure(&run(&["compile", "editable.json", "runtime.eav"])?);
        check_eq!(fs::read(temp.0.join("runtime.eav")).checked()?, bytes);
        cli_failure(&run(&["compile", "missing.json", "runtime.eav"])?);
        cli_failure(&run(&["unexpected"])?);
        Ok(())
    }

    /// Legacy migration and nondefault advanced globals survive the ordinary binary snapshot path.
    #[test]
    /// # Errors
    ///
    /// Return the first fixture failure or violated comparison with its source location.
    fn v3_input_and_complete_v4_globals_use_ordinary_prepare_and_compile() -> Result<(), String> {
        let temp = Temp::new()?;
        let file = temp.0.join("v3.eav");
        fs::write(
            &file,
            include_bytes!("../../dashboard-config/tests/fixtures/v3-default.eav"),
        )
        .checked()?;
        let legacy = prepare(Some(file.as_os_str()), &temp.0).checked()?;
        check_eq!(decode(legacy.bytes()).checked()?.config(), &default_config());
        let mut draft = default_config();
        draft.reduced_motion = true;
        draft.history_seconds = [900; 8];
        draft.led.normal.kind = LedPatternKind::Breathe;
        draft.widgets.first_mut().checked()?.advanced.smoothing_ms = 5000;
        let expected = validate(draft).checked()?;
        let bytes = compile(&expected).checked()?;
        let current = temp.0.join("v4.eav");
        fs::write(&current, &bytes).checked()?;
        let prepared = prepare(Some(current.as_os_str()), &temp.0).checked()?;
        check_eq!(prepared.bytes(), bytes);
        check_eq!(decode(prepared.bytes()).checked()?, expected);
        Ok(())
    }

    /// Hex encoding covers all byte values, zero padding and the empty-input boundary.
    #[test]
    /// # Errors
    ///
    /// Return the first fixture failure or violated comparison with its source location.
    fn byte_encoding_is_lowercase_zero_padded_and_roundtrips_every_byte() -> Result<(), String> {
        let bytes = (0..=255_u8).collect::<Vec<_>>();
        let text = hex_bytes(&bytes);
        check_eq!(text.len(), 512);
        check!(text.starts_with("000102030405060708090a0b0c0d0e0f"));
        let decoded = text
            .as_bytes()
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u8::from_str_radix(str::from_utf8(pair).checked()?, 16).checked())
            .collect::<Result<Vec<_>, String>>()?;
        check_eq!(decoded, bytes);
        check_eq!(hex_bytes(&[]), "");
        Ok(())
    }

    /// Return successful CLI `output`; include the `operation` name on failure.
    ///
    /// # Panics
    ///
    /// Fail with the stderr diagnostic if the child rejected the command.
    fn cli_success(
        output: Output,
        operation: &str,
    ) -> Output {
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
    /// A failed command fails the test.
    ///
    /// # Errors
    ///
    /// Return file read or receipt mismatches.
    fn published_snapshot(
        output: Output,
        path: &Path,
    ) -> Result<(), String> {
        let publication = cli_success(output, "write snapshot");
        let bytes = fs::read(path).checked()?;
        check_eq!(
            String::from_utf8_lossy(&publication.stdout).trim_end(),
            format!("{} bytes; SHA-256 {}", bytes.len(), sha256_hex(&bytes)),
            "the receipt must describe the published file"
        );
        Ok(())
    }

    /// Require `output` to carry ordinary exit code 1 and a nonempty rejection diagnostic.
    ///
    /// # Panics
    ///
    /// Unexpected status or missing error text fails the test.
    fn cli_failure(output: &Output) {
        assert_eq!(
            output.status.code(),
            Some(1_i32),
            "expected ordinary CLI rejection: {:?}\nstderr: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(!output.stderr.is_empty(), "CLI rejection lacked diagnostics");
    }

    /// Maximum views/widgets survive inspect/compile; invalid peers, CRC and excess bytes fail safely.
    #[test]
    /// # Errors
    ///
    /// Return the first fixture failure or violated comparison with its source location.
    fn cli_inspects_maximum_capacity_and_rejects_invalid_input_without_aborting() -> Result<(), String> {
        let temp = Temp::new()?;
        let run = |args: &[&str]| {
            Command::new(env!("CARGO_BIN_EXE_dashboard-config"))
                .current_dir(&temp.0)
                .args(args)
                .output()
                .checked()
        };
        let mut config = default_config();
        let template = config.widgets.clone();
        for view in 2..=u8::try_from(MAX_VIEWS).checked()? {
            config
                .views
                .push(View {
                    id: view,
                    name: "Maximum".try_into().checked()?,
                    orientation: None,
                })
                .checked()?;
            for prototype in &template {
                let mut widget = prototype.clone();
                widget.view = view;
                widget.id = u16::try_from(config.widgets.len().checked_add(1).checked()?).checked()?;
                config.widgets.push(widget).checked()?;
            }
        }
        check_eq!(config.widgets.len(), MAX_WIDGETS);
        config.ble.enabled = true;
        config.ble.profile = BleProfile::ObdLinkCx;
        config.ble.peer = BlePeer {
            address: [0xC1, 2, 3, 4, 5, 6],
            kind: BleAddressKind::RandomStatic,
        };
        config.ble.response_timeout_ms = BLE_RESPONSE_TIMEOUT_MAX_MS;
        let validated = validate(config.clone()).checked()?;
        fs::write(temp.0.join("maximum.json"), to_json(&validated).checked()?).checked()?;
        published_snapshot(
            run(&["compile", "maximum.json", "maximum.eav"])?,
            &temp.0.join("maximum.eav"),
        )?;
        let expected = fs::read(temp.0.join("maximum.eav")).checked()?;
        check_eq!(decode(&expected).checked()?.config(), &config);
        for input in ["maximum.json", "maximum.eav"] {
            let output = cli_success(run(&["inspect", input])?, input);
            let text = String::from_utf8(output.stdout).checked()?;
            let (summary, json) = text.split_once('\n').checked()?;
            check!(summary.starts_with("8 views; 64 widgets;"), "{summary}");
            check_eq!(from_json_bytes(json.as_bytes()).checked()?.config(), &config);
        }
        config.ble.peer.address = [0; 6];
        fs::write(temp.0.join("invalid.json"), serde_json::to_vec(&config).checked()?).checked()?;
        let mut corrupt = expected.clone();
        *corrupt.last_mut().checked()? ^= 1;
        for (name, bytes) in [("invalid.eav", corrupt), ("oversize.eav", vec![0; MAX_FILE_BYTES + 1])] {
            fs::write(temp.0.join(name), bytes).checked()?;
            cli_failure(&run(&["inspect", name])?);
            cli_failure(&run(&["compile", name, "maximum.eav"])?);
            check_eq!(fs::read(temp.0.join("maximum.eav")).checked()?, expected);
        }
        cli_failure(&run(&["inspect", "invalid.json"])?);
        cli_failure(&run(&["compile", "invalid.json", "maximum.eav"])?);
        check_eq!(fs::read(temp.0.join("maximum.eav")).checked()?, expected);
        Ok(())
    }
}
