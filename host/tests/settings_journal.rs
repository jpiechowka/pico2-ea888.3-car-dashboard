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
//! Two-sector settings journal fault injection, commit integrity and unknown-format preservation.

/// Shared assertions and checked extraction retain the caller and observed error.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;

#[cfg(test)]
mod tests {
    //! Check journal contents, generation or failure disposition against the recorded scenarios.
    use dashboard_host_validation::render::FpsMode;
    use dashboard_host_validation::settings::{self, Error, PAGE_SIZE, SECTOR_SIZE, STORAGE_SIZE, Settings, Storage};

    use super::checks::{Checked as _, check, check_eq};

    /// Independent reflected ISO-HDLC state for `bytes` from unfinalized `seed`, processing one bit at a time.
    fn reference_crc(
        seed: u32,
        bytes: &[u8],
    ) -> u32 {
        bytes.iter().fold(seed, |state, byte| {
            let mut next = state ^ u32::from(*byte);
            for _ in 0..8_u8 {
                next = (next >> 1_u32) ^ if next & 1 == 0 { 0 } else { 0xEDB8_8320 };
            }
            next
        })
    }

    /// Cross-check each public CRC path against bitwise checksums and discontiguous partial updates.
    ///
    /// # Errors
    /// Returns an error on altered seed, complement, byte order, excluded fields or parser limits.
    #[test]
    fn crc_matches_bitwise_oracle_at_all_page_splits_for_four_seeds() -> Result<(), String> {
        use dashboard_config::startup_asset;
        use dashboard_core::discovery::capture_store;

        let bytes = (0..=u8::MAX).chain((0..=u8::MAX).rev()).collect::<Vec<_>>();
        let header_crc = reference_crc(u32::MAX, bytes.get(..28).checked()?);
        for length in 0..=bytes.len() {
            let data = bytes.get(..length).checked()?;
            let checksum = !reference_crc(u32::MAX, data);
            check_eq!(dashboard_config::crc32(data), checksum);
            check_eq!(settings::crc32(data), checksum);
            check_eq!(capture_store::crc32(data), checksum);
            check_eq!(startup_asset::crc32(data), checksum);
            let asset = data.get(32..).map(|body| !reference_crc(header_crc, body));
            check_eq!(startup_asset::asset_crc32(data), asset);
            for seed in [0, u32::MAX, 0x0123_4567, 0xABCD_EF80] {
                let prefix = dashboard_config::crc_update(seed, data);
                check_eq!(prefix, reference_crc(seed, data));
                check_eq!(
                    dashboard_config::crc_update(prefix, bytes.get(length..).checked()?),
                    reference_crc(seed, &bytes)
                );
            }
        }
        Ok(())
    }

    /// Byte-addressable NOR model; partial-prefix/bit tests are software fault models, not electrical guarantees.
    #[derive(Clone)]
    struct Flash {
        /// Reserved journal bytes, initially erased to 0xFF.
        bytes: [u8; STORAGE_SIZE],
        /// Zero-based next program/erase operation number; reads are counted separately.
        operations: usize,
        /// Optional failing operation and number of leading bytes changed before error.
        cut: Option<(usize, usize)>,
        /// Fail every read before modifying its destination.
        read_error: bool,
        /// Report program success without changing storage, exercising readback verification.
        silent_write: bool,
        /// Report erase success without changing storage, exercising erase verification.
        silent_erase: bool,
        /// Zero-based next read attempt number, including failed reads.
        reads: usize,
        /// Fail exactly this numbered read in addition to the global read-error flag.
        fail_read: Option<usize>,
    }
    impl Flash {
        /// Returns an erased journal with empty counters and all fault injection disabled.
        fn blank() -> Self {
            Self {
                bytes: [255; STORAGE_SIZE],
                operations: 0,
                cut: None,
                read_error: false,
                silent_write: false,
                silent_erase: false,
                reads: 0,
                fail_read: None,
            }
        }

        /// Returns a mutable window of `length` bytes in `bytes` at journal-relative byte `offset`,
        /// requiring `alignment` in bytes.
        ///
        /// # Panics
        /// Invalid caller geometry is a fixture violation, separate from injected storage failure.
        fn window(
            bytes: &mut [u8],
            offset: u32,
            length: usize,
            alignment: usize,
        ) -> &mut [u8] {
            let at = usize::try_from(offset).unwrap_or(usize::MAX);
            assert!(at <= bytes.len(), "offset outside journal");
            assert!(at.is_multiple_of(alignment), "unaligned journal offset {at}");
            let tail = bytes.split_at_mut(at).1;
            assert!(length <= tail.len(), "journal operation exceeds storage");
            tail.split_at_mut(length).0
        }

        /// Returns the full erased page in `bytes` at page-aligned byte `offset`, including for partial or
        /// silent writes.
        ///
        /// # Panics
        /// Rejects unaligned, escaping or previously programmed pages before NOR programming.
        fn blank_page(
            bytes: &mut [u8],
            offset: u32,
        ) -> &mut [u8] {
            let page = Self::window(bytes, offset, PAGE_SIZE, PAGE_SIZE);
            assert!(page.iter().all(|byte| *byte == 255), "page reprogrammed");
            page
        }
    }
    impl Storage for Flash {
        /// Injected storage failure; the selected operation identifies its cause.
        type Error = ();

        /// Copies bytes at journal-relative `offset` into `out`, counting the attempt.
        /// Returns `Err(())` before copying on injected failure, otherwise `Ok(())`;
        /// panics if the production caller supplies an escaping range.
        fn read(
            &mut self,
            offset: u32,
            out: &mut [u8],
        ) -> Result<(), ()> {
            let fail = self.read_error || self.fail_read == Some(self.reads);
            self.reads = self.reads.strict_add(1);
            if fail {
                return Err(());
            }
            out.copy_from_slice(Self::window(&mut self.bytes, offset, out.len(), 1));
            Ok(())
        }

        /// Programs `page` at journal-relative `offset` using NOR bitwise AND.
        /// Returns an injected error after the configured prefix, or `Ok(())`, which
        /// may deliberately hide a silent write. Counts every attempt; panics for
        /// unaligned/out-of-range or previously programmed pages.
        fn program(
            &mut self,
            offset: u32,
            page: &[u8; PAGE_SIZE],
        ) -> Result<(), ()> {
            let destination = Self::blank_page(&mut self.bytes, offset);
            let cut = self.cut.filter(|entry| entry.0 == self.operations).map(|entry| entry.1);
            self.operations = self.operations.strict_add(1);
            if !self.silent_write {
                for (stored, byte) in destination.iter_mut().take(cut.unwrap_or(PAGE_SIZE)).zip(page) {
                    *stored &= *byte;
                }
            }
            if cut.is_some() { Err(()) } else { Ok(()) }
        }

        /// Erases one sector at journal-relative `offset`; counts the attempt.
        /// Returns an injected error after its prefix, otherwise `Ok(())` even when
        /// silent erase is enabled. Panics for unaligned or escaping ranges.
        fn erase(
            &mut self,
            offset: u32,
        ) -> Result<(), ()> {
            let sector = Self::window(&mut self.bytes, offset, SECTOR_SIZE, SECTOR_SIZE);
            let cut = self.cut.filter(|entry| entry.0 == self.operations).map(|entry| entry.1);
            self.operations = self.operations.strict_add(1);
            if !self.silent_erase {
                sector
                    .split_at_mut(cut.unwrap_or(SECTOR_SIZE).min(SECTOR_SIZE))
                    .0
                    .fill(255);
            }
            if cut.is_some() { Err(()) } else { Ok(()) }
        }
    }
    /// Returns deterministic valid settings from `n`: brightness modulo 101, restore 75%,
    /// odd values select PSI and FPS is Combined; every u8 input is admitted.
    ///
    /// # Errors
    /// Reports a rejected synthetic brightness or restore setting.
    fn choice(n: u8) -> Result<Settings, String> {
        Settings::new(n.rem_euclid(101), 75, !n.is_multiple_of(2), FpsMode::Combined).checked()
    }

    /// Checks standard CRC vectors, every byte-valued brightness boundary and durable default preferences.
    ///
    /// # Panics
    /// A CRC vector, brightness boundary or default preference differs from its expected value.
    #[test]
    fn settings_ranges_default_and_crc_check_vector() {
        assert_eq!(settings::crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(settings::crc32(b""), 0);
        for byte in 0..=255 {
            assert_eq!(Settings::new(byte, 100, false, FpsMode::Off).is_some(), byte <= 100);
            assert_eq!(
                Settings::new(0, byte, false, FpsMode::Off).is_some(),
                (1..=100).contains(&byte)
            );
        }
        assert_eq!(Settings::default().brightness(), 100);
        assert_eq!(Settings::default().restore_brightness(), 100);
        assert!(!Settings::default().boost_psi());
        assert_eq!(Settings::default().fps(), FpsMode::Off);
    }

    /// Returns success if blank load, unchanged saves and sector rollovers preserve the expected committed
    /// generation.
    ///
    /// # Errors
    /// The newest generation differs after rollover or a redundant save modifies storage.
    #[test]
    fn blank_roundtrip_unchanged_and_multi_sector_rollovers() -> Result<(), String> {
        let mut flash = Flash::blank();
        check_eq!(settings::load(&mut flash).checked()?.latest(), None);
        for n in 1..=45 {
            let record = settings::save(&mut flash, choice(n)?).checked()?;
            check_eq!(record.generation, u64::from(n));
            check_eq!(settings::load(&mut flash).checked()?.latest(), Some(record));
            let operations = flash.operations;
            check_eq!(settings::save(&mut flash, choice(n)?).checked()?, record);
            check_eq!(flash.operations, operations, "unchanged settings wrote flash");
        }
        Ok(())
    }

    /// Returns success if each data or commit-page cut leaves the old record or fully committed successor
    /// and permits a later save.
    ///
    /// # Errors
    /// A torn page produced a partial record or blocked the next complete save.
    #[test]
    fn every_page_cut_preserves_previous_or_fully_committed_new_record() -> Result<(), String> {
        let mut base = Flash::blank();
        let previous = settings::save(&mut base, choice(1)?).checked()?;
        for operation in 0..2 {
            for byte in 0..=PAGE_SIZE {
                let mut flash = base.clone();
                flash.operations = 0;
                flash.cut = Some((operation, byte));
                check_eq!(
                    settings::save(&mut flash, choice(2)?),
                    Err(Error::Storage(())),
                    "operation={operation} byte={byte}"
                );
                let latest = settings::load(&mut flash).checked()?.latest().checked()?;
                check!(latest == previous || (latest.generation == 2 && latest.settings == choice(2)?));
                flash.cut = None;
                let recovered = settings::save(&mut flash, choice(3)?).checked()?;
                check_eq!(recovered.settings, choice(3)?);
                check_eq!(recovered.generation, latest.generation + 1);
            }
        }
        Ok(())
    }

    /// Returns success if every failed erase prefix during rollover preserves the latest record in the
    /// other sector.
    ///
    /// # Errors
    /// The erase failed to surface an error or damaged the latest committed record.
    #[test]
    fn every_rollover_erase_cut_preserves_the_latest_other_sector() -> Result<(), String> {
        let mut base = Flash::blank();
        let mut previous = None;
        for n in 1..=16 {
            previous = Some(settings::save(&mut base, choice(n)?).checked()?);
        }
        // Both banks have data. The seventeenth value must erase only the older one.
        for byte in 0..=SECTOR_SIZE {
            let mut flash = base.clone();
            flash.operations = 0;
            flash.cut = Some((0, byte));
            check_eq!(
                settings::save(&mut flash, choice(17)?),
                Err(Error::Storage(())),
                "erase prefix {byte}"
            );
            check_eq!(settings::load(&mut flash).checked()?.latest(), previous);
        }
        Ok(())
    }

    /// Returns success if flipping any bit of the newer data or commit page selects the previous valid
    /// record.
    ///
    /// # Errors
    /// A flipped bit escaped rejection or affected the older record.
    #[test]
    fn every_single_corrupt_bit_in_a_record_pair_is_rejected() -> Result<(), String> {
        let mut base = Flash::blank();
        check_eq!(settings::save(&mut base, choice(1)?).checked()?.settings, choice(1)?);
        let previous = settings::load(&mut base).checked()?.latest();
        check_eq!(settings::save(&mut base, choice(2)?).checked()?.settings, choice(2)?);
        for byte in 512..1024 {
            for bit in 0_i32..8_i32 {
                let mut flash = base.clone();
                *flash.bytes.get_mut(byte).checked()? ^= 1 << bit;
                let scan = settings::load(&mut flash).checked()?;
                check_eq!(scan.latest(), previous, "byte {byte}, bit {bit}");
                check_eq!(scan.invalid_records(), 1);
            }
        }
        Ok(())
    }

    /// Returns success if read failure prevents mutation and silent program or erase failures fail
    /// verification.
    ///
    /// # Errors
    /// A read error reached mutation or a silent storage failure was accepted.
    #[test]
    fn read_errors_and_silent_program_or_erase_failures_never_report_saved() -> Result<(), String> {
        let mut flash = Flash::blank();
        flash.read_error = true;
        check_eq!(settings::load(&mut flash), Err(Error::Storage(())));
        check_eq!(settings::save(&mut flash, choice(1)?), Err(Error::Storage(())));
        check_eq!(flash.operations, 0);
        flash.read_error = false;
        flash.silent_write = true;
        check_eq!(settings::save(&mut flash, choice(1)?), Err(Error::Readback));
        flash.silent_write = false;
        for n in 1..=16 {
            check_eq!(settings::save(&mut flash, choice(n)?).checked()?.settings, choice(n)?);
        }
        let previous = settings::load(&mut flash).checked()?.latest();
        flash.silent_erase = true;
        check_eq!(settings::save(&mut flash, choice(17)?), Err(Error::Readback));
        check_eq!(settings::load(&mut flash).checked()?.latest(), previous);
        Ok(())
    }

    /// Returns success if duplicate generations block mutation while a wholly corrupt journal can restart
    /// at generation one.
    ///
    /// # Errors
    /// An ambiguous generation admitted a save or a corrupt journal could not restart.
    #[test]
    fn duplicated_generation_blocks_mutation_and_all_corrupt_records_fall_back() -> Result<(), String> {
        let mut flash = Flash::blank();
        check_eq!(settings::save(&mut flash, choice(1)?).checked()?.settings, choice(1)?);
        flash.bytes.copy_within(0..512, 512);
        check_eq!(settings::load(&mut flash), Err(Error::Ambiguous));
        let operations = flash.operations;
        check_eq!(settings::save(&mut flash, choice(2)?), Err(Error::Ambiguous));
        check_eq!(flash.operations, operations);
        flash.bytes.fill(0);
        let scan = settings::load(&mut flash).checked()?;
        check_eq!(scan.latest(), None);
        check_eq!(scan.invalid_records(), 16);
        check_eq!(settings::save(&mut flash, choice(3)?).checked()?.generation, 1);
        Ok(())
    }

    /// Repairs the first data/commit envelope in `flash` after deliberate mutation.
    ///
    /// Recompute CRCs and copy generation/digest bindings so semantic guards
    /// are tested independently of accidental CRC failure.
    fn repair_envelope(flash: &mut Flash) {
        let crc = settings::crc32(&flash.bytes[..252]);
        flash.bytes[252..256].copy_from_slice(&crc.to_le_bytes());
        flash.bytes.copy_within(8..16, 260);
        flash.bytes[268..272].copy_from_slice(&crc.to_le_bytes());
        let commit_crc = settings::crc32(&flash.bytes[256..272]);
        flash.bytes[272..276].copy_from_slice(&commit_crc.to_le_bytes());
    }

    /// Returns success if future schemas and lengths block writes, maximum generation cannot wrap and
    /// generation zero is invalid.
    ///
    /// # Errors
    /// A future schema permitted mutation or generation handling wrapped through zero.
    #[test]
    fn unsupported_schema_and_length_block_saves_and_generation_never_wraps() -> Result<(), String> {
        let mut base = Flash::blank();
        check_eq!(settings::save(&mut base, choice(1)?).checked()?.settings, choice(1)?);
        let mut future = base.clone();
        future.bytes[4..8].copy_from_slice(&[2, 0, 20, 0]);
        future.bytes[24..36].fill(0xA5);
        repair_envelope(&mut future);
        check_eq!(settings::load(&mut future), Err(Error::Unsupported));
        check_eq!(settings::save(&mut future, choice(2)?), Err(Error::Unsupported));
        check_eq!(future.operations, base.operations);
        for byte in [4, 5, 6, 7] {
            let mut flash = base.clone();
            *flash.bytes.get_mut(byte).checked()? ^= 1;
            repair_envelope(&mut flash);
            check_eq!(settings::load(&mut flash), Err(Error::Unsupported));
            check_eq!(settings::save(&mut flash, choice(2)?), Err(Error::Unsupported));
            check_eq!(flash.operations, base.operations);
        }
        let mut flash = base.clone();
        flash.bytes[8..16].copy_from_slice(&u64::MAX.to_le_bytes());
        repair_envelope(&mut flash);
        check_eq!(settings::save(&mut flash, choice(2)?), Err(Error::Exhausted));
        check_eq!(flash.operations, base.operations);
        flash.bytes[8..16].fill(0);
        repair_envelope(&mut flash);
        check_eq!(settings::load(&mut flash).checked()?.latest(), None);
        Ok(())
    }

    /// Returns success if repaired CRCs cannot admit invalid setting bytes or a commit copied from a
    /// foreign record.
    ///
    /// # Errors
    /// Valid CRCs concealed an invalid setting or mismatched commit record.
    #[test]
    fn intact_crc_cannot_authorize_invalid_values_or_a_foreign_commit() -> Result<(), String> {
        let mut base = Flash::blank();
        check_eq!(settings::save(&mut base, choice(1)?).checked()?.settings, choice(1)?);
        for (offset, limit) in [(16, 100), (17, 100), (18, 1), (19, 3)] {
            for value in 0..=255 {
                let mut flash = base.clone();
                *flash.bytes.get_mut(offset).checked()? = value;
                repair_envelope(&mut flash);
                check_eq!(
                    settings::load(&mut flash).checked()?.latest().is_some(),
                    value <= limit && !(offset == 17 && value == 0)
                );
            }
        }
        check_eq!(settings::save(&mut base, choice(2)?).checked()?.settings, choice(2)?);
        base.bytes.copy_within(256..512, 768);
        check_eq!(settings::load(&mut base).checked()?.latest().checked()?.generation, 1);
        Ok(())
    }

    /// Returns success if every injected read failure and torn NOR bit pattern yields only the old or fully
    /// committed new record.
    ///
    /// # Errors
    /// A read failure or torn write exposed an intermediate journal state.
    #[test]
    fn arbitrary_torn_bit_patterns_and_every_read_failure_remain_recoverable() -> Result<(), String> {
        let mut base = Flash::blank();
        let old = settings::save(&mut base, choice(1)?).checked()?;
        let mut complete = base.clone();
        complete.reads = 0;
        let new = settings::save(&mut complete, choice(2)?).checked()?;
        for read in 0..complete.reads {
            let mut flash = base.clone();
            flash.reads = 0;
            flash.fail_read = Some(read);
            check_eq!(settings::save(&mut flash, choice(2)?), Err(Error::Storage(())));
            flash.fail_read = None;
            let latest = settings::load(&mut flash).checked()?.latest().checked()?;
            check!(latest == old || latest == new);
        }
        let mut random = 0x1A38_D27B_u32;
        for case in 0_i32..1_024_i32 {
            let mut flash = base.clone();
            for byte in 512..1024 {
                random = random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                *flash.bytes.get_mut(byte).checked()? = *complete.bytes.get(byte).checked()? | random.to_be_bytes()[0];
            }
            let latest = settings::load(&mut flash).checked()?.latest().checked()?;
            check!(
                latest == old || latest == new,
                "torn write seed=0x1A38D27B index={case}"
            );
        }
        Ok(())
    }
}
