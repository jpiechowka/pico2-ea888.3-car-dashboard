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
#![deny(
    clippy::big_endian_bytes,
    clippy::float_arithmetic,
    clippy::little_endian_bytes,
    clippy::print_stderr,
    clippy::print_stdout,
    unsafe_code
)]
//! Independent clock tables, rational boundaries and serialized recipe contracts.

#[cfg(test)]
extern crate alloc;

/// Regression scenarios for the public catalogue and register selection.
#[cfg(test)]
mod tests {
    use alloc::collections::BTreeSet;
    use core::fmt::{self, Debug, Formatter};

    #[cfg(feature = "serde")]
    use dashboard_build_profiles::ResolvedClock;
    use dashboard_build_profiles::{
        ClockError,
        ClockSelection,
        CustomClock,
        ProfileId,
        ProfileKind,
        UserObservation,
        Voltage,
        catalogue,
        resolve,
    };
    #[cfg(feature = "serde")]
    use serde::Deserialize as _;
    #[cfg(feature = "serde")]
    use serde::de::value::I32Deserializer;
    #[cfg(feature = "serde")]
    use serde_json::error::Category;

    /// Keep a typed cause or both compared values for the test runner.
    struct Failure(
        /// Original error or the (context, actual, expected) comparison.
        Box<dyn Debug>,
    );

    impl From<ClockError> for Failure {
        /// Return the original clock failure `value` with its exact category.
        ///
        /// A failed exact PLL search retains `NoExactPll`.
        /// See [`failures_keep_the_first_mismatch_and_clock_cause`][test].
        ///
        /// [test]: https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-build-profiles/tests/resolver.rs
        fn from(value: ClockError) -> Self { Self(Box::new(value)) }
    }

    #[cfg(feature = "serde")]
    impl From<serde_json::Error> for Failure {
        /// Return the original JSON failure `value` with its input position.
        ///
        /// An unknown profile retains its original line and column.
        /// See [`wire_errors_keep_source_position_and_expected_type`][test].
        ///
        /// [test]: https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-build-profiles/tests/resolver.rs
        fn from(value: serde_json::Error) -> Self { Self(Box::new(value)) }
    }

    impl Debug for Failure {
        /// Describe the failed input or comparison to `f` and return its write result.
        ///
        /// Comparing 37.5 MHz with the 62.5 MHz cap reports both values in Hz.
        /// See [`failures_keep_the_first_mismatch_and_clock_cause`][test].
        ///
        /// # Errors
        ///
        /// Propagates failure to write a cause or one of the compared values.
        ///
        /// [test]: https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-build-profiles/tests/resolver.rs
        fn fmt(
            &self,
            f: &mut Formatter<'_>,
        ) -> fmt::Result {
            self.0.fmt(f)
        }
    }

    /// Compare each observation once and return both values to the test harness on mismatch.
    ///
    /// Fallible tests use the same return path for prerequisite and comparison failures.
    /// A 37.5 MHz mismatch ends the comparison before the following 15 MHz sample.
    /// See [`failures_keep_the_first_mismatch_and_clock_cause`][test].
    ///
    /// [test]: https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-build-profiles/tests/resolver.rs
    macro_rules! verify {
        ($actual:expr, $expected:expr, $($context:tt)+) => {{
            let observed_value = $actual;
            let reference_value = $expected;
            if observed_value != reference_value {
                return Err(Failure(Box::new((format!($($context)+), observed_value, reference_value))));
            }
        }};
    }

    /// A failed recipe comparison keeps its scenario and the first pair of different values.
    ///
    /// # Panics
    ///
    /// Panics if a comparison is skipped, a later error replaces the first or the PLL cause is lost.
    #[test]
    fn failures_keep_the_first_mismatch_and_clock_cause() {
        let rates = [62_500_000_u32, 37_500_000, 15_000_000];
        let result = rates.into_iter().try_for_each(|rate| {
            verify!(rate, 62_500_000, "SPI request");
            Ok(())
        });
        assert_eq!(
            format!("{result:?}"),
            r#"Err(("SPI request", 37500000, 62500000))"#,
            "first mismatch retains actual and expected Hz"
        );
        let failure = Failure::from(ClockError::NoExactPll);
        assert_eq!(format!("{failure:?}"), "NoExactPll", "preserve resolution cause");
    }

    /// A malformed JSON profile retains its location and a raw number requires a tagged enum.
    ///
    /// # Panics
    ///
    /// Panics if the failed recipe loses its input location or the visitor expects the wrong wire type.
    #[cfg(feature = "serde")]
    #[test]
    fn wire_errors_keep_source_position_and_expected_type() {
        let decoded = serde_json::from_str::<ClockSelection>(r#"{"named":"unknown"}"#);
        assert!(
            matches!(&decoded, Err(error) if error.line() == 1 && error.column() > 0),
            "unknown name must have a source position"
        );
        let original = format!("{decoded:?}");
        let reported = decoded.map_err(Failure::from);
        assert_eq!(format!("{reported:?}"), original, "preserve original JSON diagnostic");

        let number = I32Deserializer::<serde_json::Error>::new(-1);
        let unexpected = ClockSelection::deserialize(number);
        assert!(
            matches!(unexpected, Err(error) if error.to_string().contains("expected enum ClockSelection")),
            "a bare number must identify the expected external enum"
        );
    }

    /// Independent named recipe with requested and actual clocks and register encodings.
    #[derive(Clone, Copy)]
    struct ProfileCase(
        /// Catalogue identity.
        ProfileId,
        /// CPU request in Hz.
        u32,
        /// SPI request in Hz.
        u32,
        /// Regulator selection.
        Voltage,
        /// PLL reference, feedback and two post-dividers.
        (u8, u16, u8, u8),
        /// Integral output in Hz.
        u32,
        /// Displayed SPI rate in Hz.
        u32,
        /// SPI prescaler and serial clock register.
        (u8, u8),
    );

    /// Every accepted compatibility alias retains its profile and is globally unique.
    ///
    /// # Panics
    ///
    /// Panics if an alias changes, is duplicated or is missing.
    #[test]
    fn exact_all_eight_alias_sets_are_globally_unique() {
        let expected: &[&[&str]] = &[
            &[
                "stock",
                "pico2",
                "pico2-run",
                "pico2-fast",
                "pico2-fast-run",
                "pico2-150-62-1v10",
                "pico2-150-62-1v10-run",
            ],
            &["132-66", "pico2-132-66-1v10", "pico2-132-66-1v10-run"],
            &["140-70", "pico2-140-70-1v10", "pico2-140-70-1v10-run"],
            &["150-15", "pico2-150-15-1v10", "pico2-150-15-1v10-run"],
            &["250-62.5", "pico2-250-62-1v10", "pico2-250-62-1v10-run"],
            &["280-70", "pico2-280-70-1v30", "pico2-280-70-1v30-run"],
            &["290-72.5", "pico2-290-72-1v30", "pico2-290-72-1v30-run"],
            &["300-75", "pico2-300-75-1v30", "pico2-300-75-1v30-run"],
        ];
        let mut all = BTreeSet::new();
        assert_eq!(catalogue().len(), expected.len(), "one alias set per selection");
        for (entry, aliases) in catalogue().iter().zip(expected) {
            assert_eq!(entry.aliases, *aliases, "aliases for {}", entry.feature);
            for alias in entry.aliases {
                assert!(all.insert(*alias), "duplicate {alias}");
            }
        }
        assert_eq!(all.len(), 28, "preserve all accepted command aliases");
    }

    /// Every named selection round-trips its exact external snake-case identity.
    ///
    /// # Errors
    ///
    /// Reports both values on a failed comparison. Returns the serialization or decoding error with the failing input's
    /// position.
    #[cfg(feature = "serde")]
    #[test]
    fn every_named_selection_has_an_exact_serde_roundtrip() -> Result<(), Failure> {
        for (entry, name) in catalogue().iter().zip([
            "stock",
            "cpu132_spi66",
            "cpu140_spi70",
            "timing150_spi15",
            "cpu250_spi62",
            "cpu280_spi70",
            "legacy290_spi72",
            "cpu300_spi75",
        ]) {
            let expected = format!("{{\"named\":\"{name}\"}}");
            let selected = ClockSelection::named(entry.id);
            let roundtrip = serde_json::from_str::<ClockSelection>(&expected)?;
            verify!(serde_json::to_string(&selected)?, expected, "encode {name}");
            verify!(roundtrip, selected, "decode {name}");
        }
        Ok(())
    }

    /// Named and custom requests with identical numbers keep distinct admission and rounding rules.
    ///
    /// # Errors
    ///
    /// Returns the failed clock resolution or both sides of the first unexpected comparison.
    #[test]
    fn legacy_identity_survives_equal_custom_frequencies() -> Result<(), Failure> {
        let legacy = ClockSelection::named(ProfileId::Legacy290Spi72);
        let custom_request = ClockSelection::custom(legacy.requested());
        verify!(
            legacy.profile_id(),
            Some(ProfileId::Legacy290Spi72),
            "keep the catalogue identity"
        );
        verify!(
            custom_request.profile_id(),
            None,
            "a matching request still requires custom admission"
        );
        verify!(
            custom_request.requested(),
            legacy.requested(),
            "identical physical inputs"
        );
        verify!(
            custom_request != legacy,
            true,
            "the source of the request affects resolution"
        );
        let named = resolve(legacy)?;
        let exact = resolve(custom_request)?;
        verify!(
            (named.actual_cpu_hz, named.actual_spi_hz),
            (290_400_000, 48_400_000),
            "named legacy PLL"
        );
        verify!(
            (exact.actual_cpu_hz, exact.actual_spi_hz),
            (290_000_000, 72_500_000),
            "explicit exact PLL"
        );
        Ok(())
    }

    /// Named and custom debug representations retain their original variant names.
    ///
    /// # Panics
    ///
    /// Panics if stock diagnostics lose provenance or expose private storage.
    #[test]
    fn diagnostics_preserve_the_origin_of_equal_requests() {
        let stock = ClockSelection::named(ProfileId::Stock);
        let explicit = ClockSelection::custom(stock.requested());
        assert_eq!(format!("{stock:?}"), "Named(Stock)", "stock identity");
        assert_eq!(
            format!("{explicit:?}"),
            "Custom(CustomClock { cpu_hz: 150000000, spi_max_hz: 62500000, voltage: V1_10 })",
            "custom request details"
        );
    }

    /// Keep a full-width request and its origin in the previous 12-byte host footprint.
    ///
    /// # Panics
    ///
    /// Panics if the value grows, a boundary input changes or validation is skipped.
    #[test]
    fn full_width_custom_inputs_survive_until_resolution() {
        assert_eq!(size_of::<ClockSelection>(), 12, "clock request storage");
        for (cpu_hz, spi_max_hz, expected) in [
            (0, u32::MAX, ClockError::CpuOutOfRange),
            (u32::MAX, 0, ClockError::CpuOutOfRange),
            (150_000_000, u32::MAX, ClockError::SpiOutOfRange),
            (150_000_000, 0, ClockError::SpiOutOfRange),
        ] {
            let request = CustomClock {
                cpu_hz,
                spi_max_hz,
                voltage: Voltage::V1_15,
            };
            let selection = ClockSelection::custom(request);
            assert_eq!(
                selection.requested(),
                request,
                "no truncation or admission while storing inputs"
            );
            assert_eq!(
                selection.profile_id(),
                None,
                "custom input does not imply a catalogue profile"
            );
            assert_eq!(resolve(selection), Err(expected), "reject only at resolution");
        }
    }

    /// Keep the external tag even when JSON supplies equal clocks or inadmissible unsigned values.
    ///
    /// # Errors
    ///
    /// Returns a JSON error or both sides of the first wire or provenance mismatch.
    #[cfg(feature = "serde")]
    #[test]
    fn clock_wire_preserves_tags_and_unvalidated_extremes() -> Result<(), Failure> {
        for (json, selection) in [
            (
                r#"{"named":"legacy290_spi72"}"#,
                ClockSelection::named(ProfileId::Legacy290Spi72),
            ),
            (
                r#"{"custom":{"cpu_hz":290000000,"spi_max_hz":72500000,"voltage":"v1_30"}}"#,
                custom(290_000_000, 72_500_000),
            ),
            (
                r#"{"custom":{"cpu_hz":4294967295,"spi_max_hz":0,"voltage":"v1_30"}}"#,
                custom(u32::MAX, 0),
            ),
            (
                r#"{"custom":{"cpu_hz":0,"spi_max_hz":4294967295,"voltage":"v1_30"}}"#,
                custom(0, u32::MAX),
            ),
        ] {
            verify!(
                serde_json::from_str::<ClockSelection>(json)?,
                selection,
                "decode {json}"
            );
            verify!(serde_json::to_string(&selection)?, json, "encode {json}");
        }
        for invalid in [
            r#"{"named":"stock","custom":{"cpu_hz":0,"spi_max_hz":0,"voltage":"v1_30"}}"#,
            r#"{"named":"stock","named":"stock"}"#,
            r#"{"custom":{"cpu_hz":1,"cpu_hz":2,"spi_max_hz":1,"voltage":"v1_10"}}"#,
            r#"{"custom":{"cpu_hz":1,"spi_max_hz":-1,"voltage":"v1_10"}}"#,
            r#"{"custom":{"cpu_hz":1,"spi_max_hz":4294967296,"voltage":"v1_10"}}"#,
            r#"{"custom":{"cpu_hz":1,"voltage":"v1_10"}}"#,
            r#"{"cpu_hz":1,"spi_max_hz":1,"voltage":"v1_10","profile_id":null}"#,
            r#"{"named":null}"#,
            "null",
        ] {
            let parsed = serde_json::from_str::<ClockSelection>(invalid);
            verify!(
                matches!(parsed, Err(failure) if !failure.is_io()),
                true,
                "reject malformed shape {invalid}"
            );
        }
        Ok(())
    }
    /// Independently calculated register/frequency expectations, including failed legacy rounding.
    const CASES: &[ProfileCase] = &[
        ProfileCase(
            ProfileId::Stock,
            150_000_000,
            62_500_000,
            Voltage::V1_10,
            (1, 125, 5, 2),
            150_000_000,
            37_500_000,
            (2, 1),
        ),
        ProfileCase(
            ProfileId::Cpu132Spi66,
            132_000_000,
            66_000_000,
            Voltage::V1_10,
            (1, 132, 6, 2),
            132_000_000,
            66_000_000,
            (2, 0),
        ),
        ProfileCase(
            ProfileId::Cpu140Spi70,
            140_000_000,
            70_000_000,
            Voltage::V1_10,
            (1, 105, 3, 3),
            140_000_000,
            70_000_000,
            (2, 0),
        ),
        ProfileCase(
            ProfileId::Timing150Spi15,
            150_000_000,
            15_000_000,
            Voltage::V1_10,
            (1, 125, 5, 2),
            150_000_000,
            15_000_000,
            (2, 4),
        ),
        ProfileCase(
            ProfileId::Cpu250Spi62,
            250_000_000,
            62_500_000,
            Voltage::V1_10,
            (1, 125, 6, 1),
            250_000_000,
            62_500_000,
            (2, 1),
        ),
        ProfileCase(
            ProfileId::Cpu280Spi70,
            280_000_000,
            70_000_000,
            Voltage::V1_30,
            (1, 70, 3, 1),
            280_000_000,
            70_000_000,
            (2, 1),
        ),
        ProfileCase(
            ProfileId::Legacy290Spi72,
            290_000_000,
            72_500_000,
            Voltage::V1_30,
            (1, 121, 5, 1),
            290_400_000,
            48_400_000,
            (2, 2),
        ),
        ProfileCase(
            ProfileId::Cpu300Spi75,
            300_000_000,
            75_000_000,
            Voltage::V1_30,
            (1, 125, 5, 1),
            300_000_000,
            75_000_000,
            (2, 1),
        ),
    ];

    /// Return a 1.30 V custom request using `cpu_hz` and upper-bound `spi_max_hz` in Hz.
    ///
    /// A custom 290 MHz request keeps the 72.5 MHz SPI limit and avoids legacy rounding.
    /// See [`exact_custom_290_uses_second_reference_divider_without_legacy_observation`][test].
    ///
    /// [test]: https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-build-profiles/tests/resolver.rs
    const fn custom(
        cpu_hz: u32,
        spi_max_hz: u32,
    ) -> ClockSelection {
        ClockSelection::custom(CustomClock {
            cpu_hz,
            spi_max_hz,
            voltage: Voltage::V1_30,
        })
    }

    /// Named requests resolve to the frozen register table; only legacy 290 is rounded.
    ///
    /// # Errors
    ///
    /// Reports both values on a failed comparison. Returns the first unexpected named clock rejection.
    #[test]
    fn named_profiles_match_independent_clock_table() -> Result<(), Failure> {
        for &ProfileCase(id, cpu_request, spi_request, voltage, pll, cpu_actual, spi_actual, spi_div) in CASES {
            let recipe = resolve(ClockSelection::named(id))?;
            verify!(
                (recipe.requested_cpu_hz, recipe.requested_spi_hz, recipe.voltage),
                (cpu_request, spi_request, voltage),
                "request at {cpu_request} Hz and {spi_request} Hz"
            );
            verify!(
                (
                    recipe.pll.refdiv,
                    recipe.pll.fbdiv,
                    recipe.pll.postdiv1,
                    recipe.pll.postdiv2
                ),
                pll,
                "PLL fields for {cpu_request} Hz"
            );
            verify!(
                (recipe.actual_cpu_hz, recipe.actual_spi_hz),
                (cpu_actual, spi_actual),
                "rates for {cpu_request} Hz"
            );
            verify!((recipe.cpsdvsr, recipe.scr), spi_div, "divider for {spi_request} Hz");
            verify!(recipe.legacy_rounding, id == ProfileId::Legacy290Spi72, "legacy flag");
        }
        Ok(())
    }

    /// Catalogue order, aliases, warnings and observations remain aligned with profile IDs.
    ///
    /// # Panics
    ///
    /// Panics if a feature, alias, observation, label or clock no longer matches its profile.
    #[test]
    fn catalogue_has_exact_ids_and_compatibility_metadata() {
        let profiles = catalogue();
        assert_eq!(profiles.len(), 8, "eight named selections");
        for (profile, case) in profiles.iter().zip(CASES) {
            assert_eq!(profile.id, case.0, "selection identity");
            assert_eq!(case.0.profile(), profile, "lookup matches every catalogue field");
            assert_eq!(
                (profile.requested_cpu_hz, profile.requested_spi_hz, profile.voltage),
                (case.1, case.2, case.3),
                "catalogue inputs for {}",
                profile.feature
            );
            assert!(!profile.label.is_empty(), "each selection needs a label");
            assert_eq!(
                profile.panel_timing_warning,
                profile.id != ProfileId::Timing150Spi15,
                "timing reference"
            );
        }
        let metadata = [
            ("cpu150-spi62-1v10", "stock", ProfileKind::Default, None),
            ("cpu132-spi66-1v10", "132-66", ProfileKind::Candidate, None),
            ("cpu140-spi70-1v10", "140-70", ProfileKind::Candidate, None),
            ("cpu150-spi15-1v10", "150-15", ProfileKind::TimingReference, None),
            ("cpu250-spi62-1v10", "250-62.5", ProfileKind::Experimental, None),
            (
                "cpu280-spi70-1v30",
                "280-70",
                ProfileKind::Expert,
                Some(UserObservation::Working),
            ),
            (
                "cpu290-spi72-1v30",
                "290-72.5",
                ProfileKind::LegacyFailed,
                Some(UserObservation::Failed),
            ),
            ("cpu300-spi75-1v30", "300-75", ProfileKind::Experimental, None),
        ];
        assert_eq!(profiles.len(), metadata.len(), "one evidence tuple per profile");
        for (entry, (feature, alias, kind, observation)) in profiles.iter().zip(metadata) {
            assert_eq!(entry.feature, feature, "Cargo feature for {alias}");
            assert!(entry.aliases.contains(&alias), "missing {alias}");
            assert_eq!(entry.kind, kind, "profile classification for {alias}");
            assert_eq!(entry.observation, observation, "owner observation for {alias}");
        }
    }

    /// Candidate/overclock profiles require Expert; stock and timing reference do not.
    ///
    /// # Panics
    ///
    /// Panics if a named selection loses or gains its Expert gate.
    #[test]
    fn named_expert_policy_matches_accepted_workspace_contract() {
        let expected = [
            (ProfileId::Stock, false),
            (ProfileId::Cpu132Spi66, true),
            (ProfileId::Cpu140Spi70, true),
            (ProfileId::Timing150Spi15, false),
            (ProfileId::Cpu250Spi62, true),
            (ProfileId::Cpu280Spi70, true),
            (ProfileId::Legacy290Spi72, true),
            (ProfileId::Cpu300Spi75, true),
        ];
        assert_eq!(catalogue().len(), expected.len(), "all Expert policies covered");
        for (profile, (id, requires_expert)) in catalogue().iter().zip(expected) {
            assert_eq!(profile.id, id, "policy order");
            assert_eq!(
                profile.requires_expert, requires_expert,
                "Expert policy for {}",
                profile.feature
            );
        }
    }

    /// Exact custom 290 MHz uses REFDIV=2 and must not inherit named legacy rounding.
    ///
    /// # Errors
    ///
    /// Reports both values on a failed comparison. Returns a clock error if the known exact request is rejected.
    #[test]
    fn exact_custom_290_uses_second_reference_divider_without_legacy_observation() -> Result<(), Failure> {
        let recipe = resolve(custom(290_000_000, 72_500_000))?;
        verify!(
            (
                recipe.pll.refdiv,
                recipe.pll.fbdiv,
                recipe.pll.postdiv1,
                recipe.pll.postdiv2
            ),
            (2, 145, 3, 1),
            "second reference divisor"
        );
        verify!(
            (recipe.actual_cpu_hz, recipe.actual_spi_hz, recipe.cpsdvsr, recipe.scr),
            (290_000_000, 72_500_000, 2, 1),
            "exact custom rates and divisors"
        );
        verify!(!recipe.legacy_rounding, true, "legacy rounding is named-only");
        Ok(())
    }

    /// Admission range alone cannot make an unrepresentable CPU request valid.
    ///
    /// # Panics
    ///
    /// Panics if an inexact clock succeeds or returns the wrong error.
    #[test]
    fn rejects_in_range_unrepresentable_clocks_without_rounding() {
        for cpu in [12_000_000, 290_000_001, 290_399_999] {
            assert_eq!(resolve(custom(cpu, 1_000_000)), Err(ClockError::NoExactPll), "{cpu}");
        }
    }

    /// A 69 MHz SPI cap at 280 MHz resolves below 47 MHz; each neighbor has a replayable request.
    ///
    /// # Errors
    ///
    /// Reports both values on a failed comparison. Returns a clock error for an unexpected rejection or a missing SPI
    /// neighbor.
    #[test]
    fn spi_ceil_quantization_and_reproducible_neighbors() -> Result<(), Failure> {
        let recipe = resolve(custom(280_000_000, 69_000_000))?;
        verify!(
            (recipe.cpsdvsr, recipe.scr, recipe.actual_spi_hz),
            (2, 2, 46_666_666),
            "69 MHz cap"
        );
        let below = recipe.spi_neighbors.below_or_equal.ok_or(ClockError::InvalidDivider)?;
        let above = recipe.spi_neighbors.above.ok_or(ClockError::InvalidDivider)?;
        verify!(
            (below.actual_hz, below.cpsdvsr, below.scr),
            (46_666_666, 2, 2),
            "lower neighbor"
        );
        verify!(
            (above.actual_hz, above.cpsdvsr, above.scr),
            (70_000_000, 2, 1),
            "upper neighbor"
        );
        for (rate, expected) in [(below, (2, 2)), (above, (2, 1))] {
            let replayed = resolve(custom(280_000_000, rate.request_hz))?;
            verify!(
                (replayed.cpsdvsr, replayed.scr),
                expected,
                "replay at {} Hz",
                rate.request_hz
            );
        }
        verify!(
            resolve(custom(280_000_000, 70_000_000))?.actual_spi_hz,
            70_000_000,
            "exact upper neighbor rate"
        );
        Ok(())
    }

    /// Rational comparison rejects a rate above the cap even when its floored Hz matches.
    ///
    /// # Errors
    ///
    /// Reports both values on a failed comparison. Returns a clock error if the expected upper neighbor cannot be
    /// resolved.
    #[test]
    fn a_fractional_rate_above_request_stays_above_even_when_display_floor_matches() -> Result<(), Failure> {
        let recipe = resolve(custom(140_000_000, 23_333_333))?;
        verify!(
            recipe.actual_spi_hz,
            17_500_000,
            "fractional excess must select divisor eight"
        );
        let above = recipe.spi_neighbors.above.ok_or(ClockError::InvalidDivider)?;
        verify!(above.actual_hz, 23_333_333, "display rounds down");
        verify!((above.cpsdvsr, above.scr), (2, 2), "upper neighbor divides by six");
        let product = u64::from(recipe.requested_spi_hz)
            .checked_mul(6)
            .ok_or(ClockError::ArithmeticOverflow)?;
        verify!(
            u64::from(recipe.actual_cpu_hz) > product,
            true,
            "rational upper rate exceeds the request"
        );
        verify!(
            resolve(custom(140_000_000, above.request_hz))?.scr,
            2,
            "replay selects upper divisor"
        );
        Ok(())
    }

    /// Zero, one-beyond bounds and a rate above peripheral/2 fail with the appropriate category.
    ///
    /// # Panics
    ///
    /// Panics if a forbidden frequency is admitted or reports a different failure.
    #[test]
    fn rejects_public_input_bounds() {
        for cpu in [0, 11_999_999, 300_000_001, u32::MAX] {
            assert_eq!(
                resolve(custom(cpu, 1_000_000)),
                Err(ClockError::CpuOutOfRange),
                "invalid CPU {cpu}"
            );
        }
        for spi in [0, 999_999, 75_000_001, u32::MAX] {
            assert_eq!(
                resolve(custom(280_000_000, spi)),
                Err(ClockError::SpiOutOfRange),
                "invalid SPI {spi}"
            );
        }
        assert_eq!(
            resolve(custom(132_000_000, 70_000_000)),
            Err(ClockError::SpiAbovePeripheralLimit),
            "SPI exceeds half the peripheral frequency"
        );
    }

    /// Sampled exact PLLs and both SPI neighbors satisfy independent rational equations.
    ///
    /// # Errors
    ///
    /// Reports both values on a failed comparison. Returns an error if resolution, a required neighbor, replay or
    /// independent checked arithmetic fails for an admitted input pair.
    #[test]
    fn rational_pll_and_spi_invariants_hold_for_sample_grid() -> Result<(), Failure> {
        for cpu in [
            132_000_000,
            140_000_000,
            150_000_000,
            250_000_000,
            280_000_000,
            290_000_000,
            300_000_000,
        ] {
            for spi in [
                1_000_000, 15_000_000, 37_500_000, 46_000_000, 62_500_000, 69_000_000, 70_000_000, 72_500_000,
                75_000_000,
            ] {
                let limit = cpu >> 1_u32;
                if spi > limit {
                    continue;
                }
                let recipe = resolve(custom(cpu, spi))?;
                let pll = recipe.pll;
                let reference = u64::from(pll.refdiv);
                let feedback = u64::from(pll.fbdiv);
                let oscillator = 12_000_000_u64;
                let scaled_input = oscillator.checked_mul(feedback).ok_or(ClockError::ArithmeticOverflow)?;
                let scaled_output = u64::from(cpu)
                    .checked_mul(reference)
                    .and_then(|first| first.checked_mul(u64::from(pll.postdiv1)))
                    .and_then(|second| second.checked_mul(u64::from(pll.postdiv2)))
                    .ok_or(ClockError::ArithmeticOverflow)?;
                verify!(scaled_input, scaled_output, "exact PLL at {cpu} Hz");
                let vco = oscillator
                    .checked_div(reference)
                    .ok_or(ClockError::InvalidDivider)?
                    .checked_mul(feedback)
                    .ok_or(ClockError::ArithmeticOverflow)?;
                verify!(
                    (750_000_000..=1_600_000_000).contains(&vco),
                    true,
                    "invalid VCO at {cpu} Hz"
                );
                let divider = u32::from(recipe.cpsdvsr)
                    .checked_mul(u32::from(recipe.scr) + 1)
                    .ok_or(ClockError::ArithmeticOverflow)?;
                let display = cpu.checked_div(divider).ok_or(ClockError::InvalidDivider)?;
                verify!(recipe.actual_spi_hz, display, "SPI rate for {cpu} Hz / {spi} Hz");
                let cap = u64::from(spi)
                    .checked_mul(u64::from(divider))
                    .ok_or(ClockError::ArithmeticOverflow)?;
                verify!(
                    u64::from(cpu) <= cap,
                    true,
                    "rational SPI output must not exceed {spi} Hz"
                );
                let below = recipe.spi_neighbors.below_or_equal.ok_or(ClockError::InvalidDivider)?;
                verify!(
                    (below.cpsdvsr, below.scr),
                    (recipe.cpsdvsr, recipe.scr),
                    "selected lower rate"
                );
                for (neighbor, at_or_below) in [(Some(below), true), (recipe.spi_neighbors.above, false)] {
                    let Some(candidate) = neighbor else { continue };
                    verify!(
                        (1_000_000..=75_000_000).contains(&candidate.request_hz),
                        true,
                        "witness within permitted SPI range"
                    );
                    verify!(
                        candidate.request_hz <= limit,
                        true,
                        "witness exceeds the peripheral limit"
                    );
                    let reproduced = resolve(custom(cpu, candidate.request_hz))?;
                    verify!(
                        (reproduced.cpsdvsr, reproduced.scr),
                        (candidate.cpsdvsr, candidate.scr),
                        "replay at {cpu} Hz"
                    );
                    let denominator = u64::from(candidate.cpsdvsr)
                        .checked_mul(u64::from(candidate.scr) + 1)
                        .ok_or(ClockError::ArithmeticOverflow)?;
                    verify!(
                        u64::from(candidate.actual_hz),
                        u64::from(cpu)
                            .checked_div(denominator)
                            .ok_or(ClockError::InvalidDivider)?,
                        "witness display rate"
                    );
                    let scaled_cap = u64::from(spi)
                        .checked_mul(denominator)
                        .ok_or(ClockError::ArithmeticOverflow)?;
                    verify!(u64::from(cpu) <= scaled_cap, at_or_below, "correct side of the cap");
                }
            }
        }
        Ok(())
    }

    /// Typed JSON rejects unsupported voltages, extra fields, unknown IDs and integer overflow.
    ///
    /// # Errors
    ///
    /// Reports both values on a failed comparison. Returns a JSON error if a valid wire request or resolved recipe
    /// fails to round-trip.
    #[cfg(feature = "serde")]
    #[test]
    fn optional_serde_accepts_only_typed_voltages_and_exact_shapes() -> Result<(), Failure> {
        let valid = r#"{"custom":{"cpu_hz":290000000,"spi_max_hz":72500000,"voltage":"v1_30"}}"#;
        let decoded: ClockSelection = serde_json::from_str(valid)?;
        verify!(serde_json::to_string(&decoded)?, valid, "canonical custom wire form");
        // serde_json requires a string or externally tagged map at the enum boundary.
        // A numeric voltage is rejected before Serde can match a symbolic variant.
        for (invalid, category) in [
            (
                r#"{"custom":{"cpu_hz":290000000,"spi_max_hz":72500000,"voltage":"v1_35"}}"#,
                Category::Data,
            ),
            (
                r#"{"custom":{"cpu_hz":290000000,"spi_max_hz":72500000,"voltage":1.30}}"#,
                Category::Syntax,
            ),
            (
                r#"{"custom":{"cpu_hz":290000000,"spi_max_hz":72500000,"voltage":"v1_30","extra":1}}"#,
                Category::Data,
            ),
            (r#"{"named":"made_up"}"#, Category::Data),
            (
                r#"{"custom":{"cpu_hz":4294967296,"spi_max_hz":72500000,"voltage":"v1_30"}}"#,
                Category::Data,
            ),
        ] {
            let parsed = serde_json::from_str::<ClockSelection>(invalid);
            verify!(
                matches!(parsed, Err(failure) if failure.classify() == category),
                true,
                "expected the specific wire rejection for {invalid}"
            );
        }

        let resolved = resolve(decoded)?;
        verify!(
            resolved.actual_cpu_hz,
            290_000_000,
            "custom wire input must resolve exactly"
        );
        let wire = serde_json::to_string(&resolved)?;
        let roundtrip: ResolvedClock = serde_json::from_str(&wire)?;
        verify!(roundtrip, resolved, "resolved recipe round-trip");
        let profile_wire = serde_json::to_string(&catalogue().first())?;
        verify!(
            profile_wire.contains("cpu150-spi62-1v10"),
            true,
            "first profile is stock"
        );
        verify!(
            serde_json::to_string(&ClockError::NoExactPll)?,
            r#""no_exact_pll""#,
            "stable error spelling"
        );
        Ok(())
    }
}
