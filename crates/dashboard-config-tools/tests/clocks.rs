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
//! Build environment admission and generated clock/sidecar consistency.

#[cfg(test)]
mod tests {
    //! Compare emitted constants to independent integer PLL and SPI fixtures.
    use std::ffi::OsString;

    use dashboard_build_profiles::{ClockSelection, ProfileId, catalogue};
    use dashboard_config_tools::clocks::{ClockMetadata, custom_clock, generate, selection};
    use serde_json::{Value, from_slice, json};

    /// Partial triples and non-decimal values fail. All typed voltages and full triples parse.
    ///
    /// # Panics
    ///
    /// A mismatch in presence, syntax, voltage or conflicting profile admission fails the test.
    #[test]
    fn all_presence_subsets_and_invalid_decimal_inputs_fail_closed() {
        for mask in 0_u8..8 {
            let raw = [(1_u8, "50000000"), (2, "25000000"), (4, "1100")]
                .map(|(bit, value)| (mask & bit != 0).then(|| OsString::from(value)));
            assert_eq!(custom_clock(&raw).is_ok(), mask == 0 || mask == 7, "mask {mask}");
        }
        for key in 0_usize..3 {
            for bad in [
                "",
                "+1",
                "-1",
                "1.0",
                "1e3",
                "0x10",
                "1_000",
                " 1100",
                "1100\n",
                "\u{ff11}",
                "4294967296",
            ] {
                let mut raw = ["50000000", "25000000", "1100"].map(|value| Some(OsString::from(value)));
                if let Some(slot) = raw.get_mut(key) {
                    *slot = Some(bad.into());
                }
                assert!(custom_clock(&raw).is_err(), "key {key} {bad:?}");
            }
        }
        for millivolts in [1100_u32, 1150, 1200, 1250, 1300, 1050, 1350, 1111] {
            let parsed = custom_clock(&[
                Some("50000000".into()),
                Some("25000000".into()),
                Some(millivolts.to_string().into()),
            ]);
            assert_eq!(
                parsed.is_ok(),
                matches!(millivolts, 1100 | 1150 | 1200 | 1250 | 1300),
                "setpoint {millivolts}"
            );
        }
        for profile in catalogue() {
            let features = [profile.feature.to_owned()];
            for key in 0_usize..3 {
                let mut raw = [None, None, None];
                if let Some(slot) = raw.get_mut(key) {
                    *slot = Some("".into());
                }
                assert!(
                    matches!(selection(&features, &raw), Err(error) if error.contains("named profile")),
                    "key {key} conflicts"
                );
            }
        }
    }

    /// Return the generated constant source, decoded record and original JSON for named `id`.
    ///
    /// # Errors
    ///
    /// Propagate generation, UTF-8 and metadata decoding errors.
    fn generated_profile(id: ProfileId) -> Result<(String, ClockMetadata, Value), String> {
        let (generated, metadata) = generate(ClockSelection::named(id), "3", vec!["demo".into()])?;
        Ok((
            String::from_utf8(generated).map_err(|error| error.to_string())?,
            from_slice(&metadata).map_err(|error| error.to_string())?,
            from_slice(&metadata).map_err(|error| error.to_string())?,
        ))
    }

    /// Check the output rates `cpu` and `spi` in Hz against the fixture dividers and 12 MHz crystal.
    ///
    /// # Panics
    ///
    /// Fail if the `pll` or `dividers` registers do not produce the fixture frequencies.
    fn check_rates(
        cpu: u32,
        spi: u32,
        pll: (u8, u16, u8, u8),
        dividers: (u8, u8),
    ) {
        let (refdiv, fbdiv, post1, post2) = pll;
        let (cps, scr) = dividers;
        let actual_cpu = 12_000_000_u64
            .checked_div(u64::from(refdiv))
            .and_then(|frequency| frequency.checked_mul(u64::from(fbdiv)))
            .and_then(|frequency| frequency.checked_div(u64::from(post1).checked_mul(u64::from(post2))?));
        assert_eq!(actual_cpu, Some(u64::from(cpu)), "PLL arithmetic");
        assert_eq!(
            u32::from(scr)
                .checked_add(1)
                .and_then(|serial| serial.checked_mul(u32::from(cps)))
                .and_then(|divisor| cpu.checked_div(divisor)),
            Some(spi),
            "SPI arithmetic"
        );
    }

    /// Generated literals and metadata match an independent PLL/SPI table for every named profile.
    ///
    /// # Panics
    ///
    /// A missing profile, rejected recipe, changed constant or wrong divisor fails the test.
    #[test]
    fn literal_generation_matches_independent_pll_and_spi_fixtures() {
        let cases = [
            (
                ProfileId::Stock,
                150_000_000_u32,
                "150_000_000",
                37_500_000_u32,
                (1_u8, 125_u16, 5_u8, 2_u8),
                (2_u8, 1_u8),
            ),
            (
                ProfileId::Cpu132Spi66,
                132_000_000,
                "132_000_000",
                66_000_000,
                (1, 132, 6, 2),
                (2, 0),
            ),
            (
                ProfileId::Cpu140Spi70,
                140_000_000,
                "140_000_000",
                70_000_000,
                (1, 105, 3, 3),
                (2, 0),
            ),
            (
                ProfileId::Timing150Spi15,
                150_000_000,
                "150_000_000",
                15_000_000,
                (1, 125, 5, 2),
                (2, 4),
            ),
            (
                ProfileId::Cpu250Spi62,
                250_000_000,
                "250_000_000",
                62_500_000,
                (1, 125, 6, 1),
                (2, 1),
            ),
            (
                ProfileId::Cpu280Spi70,
                280_000_000,
                "280_000_000",
                70_000_000,
                (1, 70, 3, 1),
                (2, 1),
            ),
            (
                ProfileId::Legacy290Spi72,
                290_400_000,
                "290_400_000",
                48_400_000,
                (1, 121, 5, 1),
                (2, 2),
            ),
            (
                ProfileId::Cpu300Spi75,
                300_000_000,
                "300_000_000",
                75_000_000,
                (1, 125, 5, 1),
                (2, 1),
            ),
        ];
        assert_eq!(cases.len(), catalogue().len(), "every profile must be represented");
        for (id, cpu, literal, spi, (refdiv, fbdiv, post1, post2), (cps, scr)) in cases {
            let result = generated_profile(id);
            let clock = result.as_ref().map(|parsed| parsed.1.clock);
            assert_eq!(clock.map(|value| value.actual_cpu_hz), Ok(cpu), "CPU Hz");
            assert_eq!(clock.map(|value| value.actual_spi_hz), Ok(spi), "SPI Hz");
            assert_eq!(
                result.as_ref().map(|parsed| parsed.2.get("clock")?.get("pll")),
                Ok(Some(
                    &json!({"refdiv":refdiv,"fbdiv":fbdiv,"postdiv1":post1,"postdiv2":post2})
                )),
                "PLL divider JSON"
            );
            assert_eq!(clock.map(|value| value.cpsdvsr), Ok(cps), "even prescaler");
            assert_eq!(clock.map(|value| value.scr), Ok(scr), "serial clock rate");
            let source = result.as_ref().map(|parsed| &parsed.0);
            assert!(
                source.is_ok_and(|text| text.contains(&format!("ACTUAL_CPU_HZ: u32 = {literal};"))),
                "grouped CPU Hz"
            );
            assert!(
                source.is_ok_and(|text| text.contains(&format!("post_div1: {post1}, post_div2: {post2}"))),
                "post dividers"
            );
            check_rates(cpu, spi, (refdiv, fbdiv, post1, post2), (cps, scr));
        }
    }

    /// Every pair of distinct clock features conflicts. Absent and explicit stock agree.
    ///
    /// # Panics
    ///
    /// A mixed profile, missing stock or changed default fails the test.
    #[test]
    fn pair_conflicts_and_stock_default_identity_are_exact() {
        let mut rows = catalogue().iter();
        while let Some(left) = rows.next() {
            for right in rows.as_slice() {
                let pair = [left.feature.into(), right.feature.into()];
                assert!(
                    matches!(selection(&pair, &[None, None, None]), Err(error) if error.contains("Only one")),
                    "distinct profiles"
                );
            }
        }
        let stock = ClockSelection::named(ProfileId::Stock);
        assert_eq!(selection(&[], &[None, None, None]), Ok(stock), "default stock");
        let explicit = catalogue().first().ok_or_else(|| "missing stock".to_owned());
        assert_eq!(
            explicit.and_then(|profile| selection(&[profile.feature.into()], &[None, None, None])),
            Ok(stock),
            "explicit stock"
        );
    }

    /// Non-Unicode environment bytes fail explicitly instead of selecting defaults.
    ///
    /// # Panics
    ///
    /// Accepting malformed host text fails the test.
    #[cfg(any(unix, windows))]
    #[test]
    fn non_unicode_clock_is_not_ignored() {
        #[cfg(unix)]
        let invalid = {
            use std::os::unix::ffi::OsStringExt as _;
            OsString::from_vec(vec![255])
        };
        #[cfg(windows)]
        let invalid = {
            use std::os::windows::ffi::OsStringExt as _;
            OsString::from_wide(&[0xD800])
        };
        assert!(
            custom_clock(&[Some(invalid), Some("25000000".into()), Some("1100".into())]).is_err(),
            "clock input must be Unicode"
        );
    }
}
