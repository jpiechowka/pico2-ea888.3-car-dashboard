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
//! CLI profile identity, closed option parsing and legacy capture replay coverage.
#[cfg(test)]
#[path = "../../dashboard-config/tests/support/mod.rs"]
pub mod support;

#[cfg(test)]
mod tests {
    //! Check each exported recipe and refusal using the actual CLI.
    use std::process::{Command, Output};

    use serde_json::{Value, json};

    use super::support::{Checked as _, check, check_eq};

    /// Invoke the built CLI with `args`; return captured output, with the child exit status.
    ///
    /// # Errors
    ///
    /// Return process launch and capture failures.
    fn invoke(args: &[&str]) -> Result<Output, String> {
        Command::new(env!("CARGO_BIN_EXE_dashboard-config"))
            .args(args)
            .output()
            .checked()
    }
    /// Return successful CLI JSON for `args`.
    ///
    /// # Errors
    ///
    /// Return child failures with stderr or a JSON decoding error.
    fn json(args: &[&str]) -> Result<Value, String> {
        let output = invoke(args)?;
        check!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        serde_json::from_slice(&output.stdout).checked()
    }

    /// Catalogue export preserves failed legacy evidence and separate requested/actual clocks.
    #[test]
    /// # Errors
    ///
    /// Return the first fixture failure or violated comparison with its source location.
    fn profiles_export_requested_and_actual_legacy_identity() -> Result<(), String> {
        let data = json(&["profiles"])?;
        check_eq!(data.pointer("/schema_version").checked()?, &1_u32);
        check_eq!(data.pointer("/profiles").checked()?.as_array().checked()?.len(), 8);
        let legacy = data.pointer("/profiles/6").checked()?;
        check_eq!(legacy.pointer("/profile/aliases/0").checked()?, "290-72.5");
        check_eq!(legacy.pointer("/profile/observation").checked()?, "failed");
        check_eq!(legacy.pointer("/clock/requested_cpu_hz").checked()?, &290_000_000_u32);
        check_eq!(legacy.pointer("/clock/actual_cpu_hz").checked()?, &290_400_000_u32);
        check_eq!(legacy.pointer("/clock/actual_spi_hz").checked()?, &48_400_000_u32);
        check!(data.to_string().len() < 0x0001_0000);
        Ok(())
    }

    /// Defaults and explicit false flags produce the exact shared feature set, including vehicle BLE.
    #[test]
    /// # Errors
    ///
    /// Return the first fixture failure or violated comparison with its source location.
    fn build_options_defaults_and_false_features_are_exact() -> Result<(), String> {
        let defaults = json(&["build-options"])?;
        check_eq!(defaults.pointer("/requested/clock/named").checked()?, "stock");
        check_eq!(
            defaults.pointer("/features").checked()?,
            &json!(["cpu150-spi62-1v10", "demo", "frame-trace", "simple-outline", "te-trace"])
        );
        let data = json(&[
            "build-options",
            "--mode",
            "vehicle",
            "--profile",
            "150-15",
            "--simple-outline",
            "false",
            "--frame-trace",
            "false",
            "--te-trace",
            "false",
            "--serial-display",
            "true",
            "--full-frame",
            "true",
            "--optimization",
            "s",
        ])?;
        check_eq!(
            data.pointer("/features").checked()?,
            &json!(["ble-obd", "cpu150-spi15-1v10", "full-frame", "serial-display"])
        );
        check_eq!(data.pointer("/requested/optimization").checked()?, "size_s");
        Ok(())
    }

    /// Explicit 290 MHz custom input resolves exactly and carries no named legacy rounding flag.
    #[test]
    /// # Errors
    ///
    /// Return the first fixture failure or violated comparison with its source location.
    fn exact_custom_clock_is_not_legacy_rounding() -> Result<(), String> {
        let data = json(&[
            "build-options",
            "--cpu-hz",
            "290000000",
            "--spi-hz",
            "72500000",
            "--vsel-mv",
            "1300",
            "--expert",
            "true",
        ])?;
        check_eq!(
            data.pointer("/clock/pll").checked()?,
            &json!({"refdiv":2_u32,"fbdiv":145_u32,"postdiv1":3_u32,"postdiv2":1_u32})
        );
        check_eq!(data.pointer("/clock/actual_cpu_hz").checked()?, &290_000_000_u32);
        check_eq!(data.pointer("/clock/actual_spi_hz").checked()?, &72_500_000_u32);
        check_eq!(data.pointer("/clock/legacy_rounding").checked()?, &false);
        check_eq!(
            data.pointer("/features").checked()?,
            &json!(["demo", "frame-trace", "simple-outline", "te-trace"])
        );
        Ok(())
    }

    /// Invalid aliases, conflicts, unknown options, decimal forms and PLL requests emit no success JSON.
    #[test]
    /// # Errors
    ///
    /// Return the first fixture failure or violated comparison with its source location.
    fn bad_cli_requests_never_emit_success_json() -> Result<(), String> {
        for args in [
            vec!["build-options", "--profile", "280-70"],
            vec!["build-options", "--profile", "legacy290-72.5", "--expert", "true"],
            vec![
                "build-options",
                "--profile",
                "stock",
                "--cpu-hz",
                "50000000",
                "--spi-hz",
                "25000000",
                "--vsel-mv",
                "1100",
                "--expert",
                "true",
            ],
            vec!["build-options", "--cpu-hz", "50000000", "--expert", "true"],
            vec!["build-options", "--mode", "demo", "--mode", "vehicle"],
            vec!["build-options", "--optimization", "1"],
            vec!["build-options", "--features", "target-bench"],
            vec!["build-options", "--env", "RUSTFLAGS=anything"],
        ] {
            let output = invoke(&args)?;
            check!(!output.status.success(), "{args:?}");
            check!(output.stdout.is_empty(), "{args:?}");
        }
        for bad in [
            "",
            "+50000000",
            "-50000000",
            "50.0",
            "5e7",
            "0x2faf080",
            "50_000_000",
            " 50000000",
            "50000000\n",
            "\u{ff15}\u{ff10}",
            "4294967296",
            "290000001",
        ] {
            let output = invoke(&[
                "build-options",
                "--cpu-hz",
                bad,
                "--spi-hz",
                "25000000",
                "--vsel-mv",
                "1100",
                "--expert",
                "true",
            ])?;
            check!(!output.status.success(), "{bad:?}");
            check!(output.stdout.is_empty());
        }
        Ok(())
    }

    /// Capture-only benchmark flags stay outside normalized Studio recipes; Expert still gates clocks.
    #[test]
    /// # Errors
    ///
    /// Return the first fixture failure or violated comparison with its source location.
    fn capture_adapter_keeps_benchmark_separate_and_requires_expert() -> Result<(), String> {
        let unavailable = json(&["capture-options", "--features", "frame-trace"])?;
        check_eq!(unavailable.pointer("/legacy_unavailable_backend").checked()?, &true);
        check_eq!(
            unavailable.pointer("/features").checked()?,
            &json!(["frame-trace", "simple-outline"])
        );
        let benchmark = json(&[
            "capture-options",
            "--features",
            "target-bench,ble-obd,frame-trace,te-trace",
            "--no-default-features",
            "false",
        ])?;
        check_eq!(benchmark.pointer("/benchmark").checked()?, &true);
        check_eq!(benchmark.pointer("/legacy_stock").checked()?, &true);
        check_eq!(benchmark.pointer("/normalized/requested/mode").checked()?, "vehicle");
        check!(
            benchmark
                .pointer("/features")
                .checked()?
                .as_array()
                .checked()?
                .contains(&json!("target-bench"))
        );
        check!(
            !benchmark
                .pointer("/normalized/features")
                .checked()?
                .as_array()
                .checked()?
                .contains(&json!("target-bench"))
        );
        check!(
            !invoke(&["capture-options", "--features", "cpu280-spi70-1v30,demo"])?
                .status
                .success()
        );
        let data = json(&[
            "capture-options",
            "--features",
            "cpu280-spi70-1v30,demo",
            "--expert",
            "true",
            "--optimization",
            "2",
        ])?;
        check_eq!(data.pointer("/optimization").checked()?, "2");
        check_eq!(data.pointer("/normalized/requested/expert").checked()?, &true);
        Ok(())
    }

    /// An absent historical backend remains absent; explicit normalized vehicle recipes retain BLE.
    #[test]
    /// # Errors
    ///
    /// Return the first fixture failure or violated comparison with its source location.
    fn legacy_unavailable_capture_never_enables_vehicle_transport() -> Result<(), String> {
        for features in ["", "target-bench"] {
            for no_default in ["false", "true"] {
                let result = json(&[
                    "capture-options",
                    "--features",
                    features,
                    "--no-default-features",
                    no_default,
                ])?;
                check_eq!(result.pointer("/legacy_unavailable_backend").checked()?, &true);
                check_eq!(result.pointer("/normalized/requested/mode").checked()?, "vehicle");
                check!(
                    !result
                        .pointer("/features")
                        .checked()?
                        .as_array()
                        .checked()?
                        .contains(&json!("ble-obd"))
                );
                check!(
                    !result
                        .pointer("/features")
                        .checked()?
                        .as_array()
                        .checked()?
                        .contains(&json!("demo"))
                );
            }
        }
        for features in ["demo", "ble-obd", "longan-rx12"] {
            check_eq!(
                json(&["capture-options", "--features", features])?
                    .pointer("/legacy_unavailable_backend")
                    .checked()?,
                &false
            );
        }
        let normalized = json(&["build-options", "--mode", "vehicle"])?;
        let result = json(&["capture-options", "--normalized-json", &normalized.to_string()])?;
        check_eq!(result.pointer("/legacy_unavailable_backend").checked()?, &false);
        check!(
            result
                .pointer("/features")
                .checked()?
                .as_array()
                .checked()?
                .contains(&json!("ble-obd"))
        );
        Ok(())
    }

    /// All 32 feature-boolean combinations and four optimization modes survive CLI normalization.
    #[test]
    /// # Errors
    ///
    /// Return the first fixture failure or violated comparison with its source location.
    fn every_boolean_combination_and_optimization_survives_normalization() -> Result<(), String> {
        for mask in 0_u8..32 {
            let enabled: Vec<_> = (0_u32..5)
                .map(|shift| if mask & (1_u8 << shift) == 0 { "false" } else { "true" })
                .collect();
            let normalized = json(&[
                "build-options",
                "--simple-outline",
                *enabled.first().checked()?,
                "--serial-display",
                *enabled.get(1).checked()?,
                "--full-frame",
                *enabled.get(2).checked()?,
                "--frame-trace",
                *enabled.get(3).checked()?,
                "--te-trace",
                *enabled.get(4).checked()?,
            ])?;
            for (shift, feature) in [
                "simple-outline",
                "serial-display",
                "full-frame",
                "frame-trace",
                "te-trace",
            ]
            .iter()
            .enumerate()
            {
                check_eq!(
                    normalized
                        .pointer("/features")
                        .checked()?
                        .as_array()
                        .checked()?
                        .contains(&json!(feature)),
                    mask & (1_u8 << shift) != 0
                );
            }
        }
        for (argument, wire) in [("3", "speed3"), ("2", "speed2"), ("s", "size_s"), ("z", "size_z")] {
            check_eq!(
                json(&["build-options", "--optimization", argument])?
                    .pointer("/requested/optimization")
                    .checked()?,
                wire
            );
        }
        Ok(())
    }

    /// Forged derived clocks and oversized normalized JSON cannot enter capture replay.
    #[test]
    /// # Errors
    ///
    /// Return the first fixture failure or violated comparison with its source location.
    fn capture_rejects_tampered_and_oversized_normalized_evidence() -> Result<(), String> {
        let mut normalized = json(&["build-options"])?;
        *normalized.pointer_mut("/clock/actual_cpu_hz").checked()? = json!(140_000_000_u32);
        check!(
            !invoke(&["capture-options", "--normalized-json", &normalized.to_string()])?
                .status
                .success()
        );
        let padded = format!("{}{}", json(&["build-options"])?, " ".repeat(4096));
        check!(
            !invoke(&["capture-options", "--normalized-json", &padded])?
                .status
                .success()
        );
        Ok(())
    }

    /// Longan stays explicit; conflicting backends and tampered normalized features are rejected.
    #[test]
    /// # Errors
    ///
    /// Return the first fixture failure or violated comparison with its source location.
    fn explicit_legacy_transport_is_preserved_and_backend_conflicts_rejected() -> Result<(), String> {
        let data = json(&["capture-options", "--features", "longan-rx12"])?;
        check_eq!(data.pointer("/schema_version").checked()?, &2_u32);
        check_eq!(data.pointer("/legacy_longan_backend").checked()?, &true);
        check_eq!(data.pointer("/legacy_unavailable_backend").checked()?, &false);
        check_eq!(
            data.pointer("/features").checked()?,
            &json!(["longan-rx12", "simple-outline"])
        );
        for features in ["", "demo", "ble-obd"] {
            check_eq!(
                json(&["capture-options", "--features", features])?
                    .pointer("/legacy_longan_backend")
                    .checked()?,
                &false
            );
        }
        for features in [
            "demo,ble-obd",
            "demo,longan-rx12",
            "ble-obd,longan-rx12",
            "demo,ble-obd,longan-rx12",
        ] {
            let output = invoke(&["capture-options", "--features", features])?;
            check!(!output.status.success(), "{features}");
            check!(output.stdout.is_empty());
        }
        let mut stale = json(&["build-options", "--mode", "vehicle"])?;
        let features = stale.pointer_mut("/features").checked()?.as_array_mut().checked()?;
        let index = features.iter().position(|name| name == "ble-obd").checked()?;
        *features.get_mut(index).checked()? = json!("longan-rx12");
        check!(
            !invoke(&["capture-options", "--normalized-json", &stale.to_string()])?
                .status
                .success()
        );
        Ok(())
    }
}
