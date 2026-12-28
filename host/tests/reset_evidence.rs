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
//! Retained reset evidence integrity and conservative RP2350 watchdog/ROM metadata classification.

/// Shared assertions and checked extraction retain the caller and observed error.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;

#[cfg(test)]
mod tests {
    //! Exercise reset classification, torn publication and reserved status bits.
    use dashboard_core::health::Fault;
    use dashboard_core::health::reset::{
        BootEvidence,
        RecoveryCause,
        ResetRecord,
        ResetStage,
        boot_type_from_sys_info,
    };

    use super::checks::{Checked as _, check, check_eq};

    /// Nonzero unknown hardware reasons remain faults for ambiguous boot types; raw zero does not invent a watchdog
    /// event.
    ///
    /// # Panics
    /// Fails if an unknown hardware cause disappears or a zero reason becomes a fault.
    #[test]
    fn hardware_reason_and_rom_boot_type_do_not_hide_unknown_watchdogs() {
        for raw in [1, 2, 3, 4, 0x8000_0000, u32::MAX] {
            for boot in [None, Some(0), Some(0x80), Some(1), Some(0xFF)] {
                let evidence = BootEvidence::capture(raw, boot, [0; 4]);
                assert!(evidence.watchdog_fault(), "raw={raw} boot={boot:?}");
                assert_eq!(evidence.raw_reason, raw);
                assert_eq!(evidence.boot_type, boot);
            }
        }
        for boot in [None, Some(0), Some(2), Some(0xFF)] {
            let evidence = BootEvidence::capture(0, boot, [0; 4]);
            assert!(!evidence.watchdog_fault());
            assert_eq!(evidence.label(), "OTHER");
        }
        for (raw, label) in [(1, "WD TIMEOUT"), (2, "WD FORCED"), (3, "WD BOTH"), (4, "WD UNKNOWN")] {
            assert_eq!(BootEvidence::capture(raw, Some(0), [0; 4]).label(), label);
        }
    }

    /// Only recognized intentional ROM boot types normalize known watchdog bits, never reserved hardware reasons.
    ///
    /// # Panics
    /// Fails if an unrecognized ROM boot clears a watchdog indication.
    #[test]
    fn only_documented_intentional_boot_types_normalize_watchdog_reason() {
        for boot in [2, 3, 4, 13, 0x82, 0x83, 0x84, 0x8D] {
            for raw in [1, 2, 3] {
                let evidence = BootEvidence::capture(raw, Some(boot), ResetRecord::booting().encode());
                assert!(!evidence.watchdog_fault());
                assert_eq!(evidence.label(), "ROM REBOOT");
                assert_eq!(evidence.previous, None);
            }
        }
        // A reserved hardware bit must remain visible even with a known ROM boot.
        assert!(BootEvidence::capture(4, Some(2), [0; 4]).watchdog_fault());
    }

    /// Source-derived NORMAL reboot scratch writes can invalidate retained context while leaving ambiguous TIMER/type0
    /// evidence.
    ///
    /// # Panics
    /// Fails if an ambiguous ROM reset is reported as proven healthy.
    #[test]
    fn normal_rom_reboot_can_look_like_a_watchdog_timeout_without_retained_context() {
        // picotool 2.3.1 NORMAL reboot uses delay=500 ms, param0=BOOT_PARTITION_NONE
        // (-1 as u32), param1=0. RP2350 A2 varm_reboot writes params to scratch2/3,
        // clears scratch4 and enables the timer. See the pinned sources in
        // docs/validation/probe-slot4-followup-2026-10-21.md. This is a source-derived
        // fixture, not a hardware reset simulation or evidence of a startup stall.
        for stage in [
            ResetStage::Booting,
            ResetStage::Supervised,
            ResetStage::Failure(RecoveryCause::Input),
        ] {
            let before = ResetRecord { stage, elapsed_ms: 931 };
            let mut scratch = before.encode();
            scratch[2] = u32::MAX;
            scratch[3] = 0;
            let after = BootEvidence::capture(1, Some(0), scratch);
            assert_eq!(after.raw_reason, 1);
            assert_eq!(after.boot_type, Some(0));
            assert_eq!(after.previous, None);
            assert_eq!(after.label(), "WD TIMEOUT");
            assert!(after.watchdog_fault());

            // The same metadata with an intact record must retain its observation.
            // Neither missing context nor NORMAL type is a reason to suppress a fault.
            assert_eq!(
                BootEvidence::capture(1, Some(0), before.encode()).previous,
                Some(before)
            );
        }
    }

    /// `SYS_INFO` admits only its exact supported return shape and retains the chained-boot flag in the boot byte.
    ///
    /// # Panics
    /// Fails if a malformed system-information reply is admitted.
    #[test]
    fn rom_reply_requires_exact_supported_shape_and_preserves_chained_flag() {
        let words = [0x40, 0x0099_8255, 0, 0, 0];
        assert_eq!(boot_type_from_sys_info(5, words), Some(0x82));
        for status in [-19_i32, -1_i32, 0_i32, 1_i32, 4_i32, 6_i32] {
            assert_eq!(boot_type_from_sys_info(status, words), None);
        }
        for flags in [0, 0x20, 0x41, u32::MAX] {
            assert_eq!(boot_type_from_sys_info(5, [flags, 0x0200, 0, 0, 0]), None);
        }
    }

    /// All retained stage/time combinations round-trip, but an unrelated nonwatchdog boot cannot reuse stale scratch
    /// evidence.
    ///
    /// # Errors
    /// Returns an error on a changed reset stage or stale metadata accepted without a watchdog event.
    #[test]
    fn retained_record_roundtrips_all_stages_and_rejects_nonwatchdog_stale_words() -> Result<(), String> {
        let mut stages = vec![ResetStage::Booting, ResetStage::Supervised];
        for code in 1..=12 {
            stages.push(ResetStage::Failure(RecoveryCause::from_code(code).checked()?));
        }
        for stage in stages {
            for elapsed_ms in [0, 1, 15_000, u32::MAX] {
                let record = ResetRecord { stage, elapsed_ms };
                check_eq!(ResetRecord::decode(record.encode()), Some(record));
                check_eq!(
                    BootEvidence::capture(1, Some(0), record.encode()).previous,
                    Some(record)
                );
                check!(
                    BootEvidence::capture(0, Some(0), record.encode()).previous.is_none(),
                    "nonwatchdog boot reused {record:?}"
                );
            }
        }
        Ok(())
    }

    /// Every single-bit corruption and intermediate commit write is rejected until the final valid record is published.
    ///
    /// # Errors
    /// Returns an error on an invalid register index, an accepted bit flip or an incorrectly committed prefix.
    #[test]
    fn scratch_corruption_and_interrupted_publication_cannot_become_evidence() -> Result<(), String> {
        let before = ResetRecord::booting();
        let after = ResetRecord {
            stage: ResetStage::Failure(RecoveryCause::Input),
            elapsed_ms: 931,
        };
        let encoded = after.encode();
        for word in 0..4 {
            for bit in 0_i32..32_i32 {
                let mut broken = encoded;
                *broken.get_mut(word).checked()? ^= 1 << bit;
                check_eq!(ResetRecord::decode(broken), None, "word={word} bit={bit}");
            }
        }
        let mut scratch = before.encode();
        for (step, (index, value)) in after.scratch_writes().into_iter().enumerate() {
            check!(index < scratch.len(), "invalid scratch register {index}");
            *scratch.get_mut(index).checked()? = value;
            if step < 4 {
                check_eq!(ResetRecord::decode(scratch), None);
            } else {
                check_eq!(ResetRecord::decode(scratch), Some(after));
            }
        }
        check_eq!(ResetRecord::decode([0; 4]), None);
        check_eq!(ResetRecord::decode([u32::MAX; 4]), None);
        let mut rom_overwrite = encoded;
        rom_overwrite[2] = 0;
        rom_overwrite[3] = 0;
        check_eq!(ResetRecord::decode(rom_overwrite), None);
        Ok(())
    }

    /// Frozen independent CRC fixtures reject future versions, reserved bits and unknown stage codes even with repaired
    /// CRCs.
    ///
    /// # Panics
    /// Fails if reserved values pass decoding with a repaired checksum.
    #[test]
    fn frozen_scratch_fixture_rejects_future_version_reserved_bits_and_unknown_stage() {
        // Independent CRC-32/ISO-HDLC fixtures, computed with Python zlib over the
        // three preceding little-endian words. A repaired CRC cannot admit new semantics.
        let valid = [0x5744_5231, 0x0100_0015, 931, 0x014A_4DC9];
        assert_eq!(
            ResetRecord::decode(valid),
            Some(ResetRecord {
                stage: ResetStage::Failure(RecoveryCause::Input),
                elapsed_ms: 931,
            })
        );
        for unknown in [
            [0x5744_5231, 0x0200_0015, 931, 0x46EA_3719],
            [0x5744_5231, 0x0100_0115, 931, 0xA73D_467D],
            [0x5744_5231, 0x0100_00FF, 931, 0x135A_7460],
        ] {
            assert_eq!(ResetRecord::decode(unknown), None);
        }
    }

    /// Exhausts raw reason bits and boot bytes to preserve faults except the explicit intentional reboot allowlist.
    ///
    /// # Panics
    /// Fails if any unknown hardware cause is silently normalized.
    #[test]
    fn every_raw_bit_and_unknown_boot_byte_remains_conservative() {
        for bit in 0_i32..32_i32 {
            assert!(BootEvidence::capture(1 << bit, None, [0; 4]).watchdog_fault());
        }
        for boot in 0..=255 {
            let fault = BootEvidence::capture(1, Some(boot), [0; 4]).watchdog_fault();
            assert_eq!(fault, ![2, 3, 4, 13, 130, 131, 132, 141].contains(&boot));
        }
    }

    /// The first failure's stage/time survive later feeds/faults, and elapsed milliseconds saturate instead of
    /// wrapping.
    ///
    /// # Panics
    /// Fails if a later report replaces the first retained failure.
    #[test]
    fn first_failure_survives_later_feeds_and_failure_reports() {
        let mut record = ResetRecord::booting();
        assert_eq!(record.stage, ResetStage::Booting);
        record.supervised(50);
        assert_eq!(
            record,
            ResetRecord {
                stage: ResetStage::Supervised,
                elapsed_ms: 50
            }
        );
        record.fail(RecoveryCause::Display, 95);
        record.supervised(110);
        record.fail(RecoveryCause::RadioFatal, 120);
        assert_eq!(
            record,
            ResetRecord {
                stage: ResetStage::Failure(RecoveryCause::Display),
                elapsed_ms: 95
            }
        );
        assert_eq!(ResetRecord::booting().stage, ResetStage::Booting);
        let mut saturated = ResetRecord::booting();
        saturated.supervised(u64::MAX);
        assert_eq!(saturated.elapsed_ms, u32::MAX);
        saturated.fail(RecoveryCause::Clock, u64::MAX);
        assert_eq!(saturated.elapsed_ms, u32::MAX);
    }

    /// Stable recovery/stage codes round-trip only their admitted values and every progress-monitor fault maps
    /// explicitly.
    ///
    /// # Panics
    /// Fails if an unknown code is decoded or a monitor fault loses its assigned code.
    #[test]
    fn stable_codes_reject_future_values_and_map_every_monitor_fault() {
        for (code, cause) in [
            (1, RecoveryCause::Clock),
            (2, RecoveryCause::Supervisor),
            (3, RecoveryCause::Acquisition),
            (4, RecoveryCause::Rendering),
            (5, RecoveryCause::Input),
            (6, RecoveryCause::Display),
            (7, RecoveryCause::Maintenance),
            (8, RecoveryCause::RadioFatal),
            (9, RecoveryCause::RadioStalled),
            (10, RecoveryCause::RadioStartup),
            (11, RecoveryCause::DisplayFatal),
            (12, RecoveryCause::RecoveryRequested),
        ] {
            assert_eq!(RecoveryCause::from_code(code), Some(cause));
            assert_eq!(cause.code(), code);
        }
        let faults = [
            (Fault::Clock, RecoveryCause::Clock),
            (Fault::Supervisor, RecoveryCause::Supervisor),
            (Fault::Acquisition, RecoveryCause::Acquisition),
            (Fault::Rendering, RecoveryCause::Rendering),
            (Fault::Input, RecoveryCause::Input),
            (Fault::Display, RecoveryCause::Display),
            (Fault::Maintenance, RecoveryCause::Maintenance),
        ];
        for (fault, cause) in faults {
            assert_eq!(RecoveryCause::from(fault), cause);
        }
        for code in 0..=255 {
            let decoded_cause = RecoveryCause::from_code(code);
            assert_eq!(decoded_cause.is_some(), (1..=12).contains(&code));
            if let Some(cause) = decoded_cause {
                assert_eq!(cause.code(), code);
            }
            let decoded_stage = ResetStage::from_code(code);
            assert_eq!(decoded_stage.is_some(), matches!(code, 1 | 2 | 17..=28));
            if let Some(stage) = decoded_stage {
                assert_eq!(stage.code(), code);
            }
        }
    }
}
