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
//! Four-slot journal fault injection and payload admission: committed-generation recovery, unknown-copy protection and
//! explicit reset.

#[path = "../../firmware/ble-probe/src/capture_admission.rs"]
pub mod admission;
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;
#[cfg(test)]
#[path = "probe_capture/nor.rs"]
pub mod nor;
#[cfg(test)]
mod tests {
    //! Exercise the opaque journal and payload-aware admission over the same interruptible NOR storage.
    use dashboard_core::discovery::capture_store as journal;
    use embassy_futures::block_on;
    use journal::*;

    use super::admission;
    use super::checks::{Checked as _, check, check_eq};
    use super::nor::{Flash, FlashError};

    // Keep envelope checksums valid while testing semantic rejection. CRC itself has
    // separate published check vectors and a frozen independently generated fixture.
    /// Writes the little-endian CRC of `page` ranges 0..32 and 36..256 into bytes 32..36.
    ///
    /// # Errors
    /// Returns an error before writing if the page is shorter than 256 bytes.
    fn fix_page_crc(page: &mut [u8]) -> Result<(), String> {
        let mut protected = page.get(..32).checked()?.to_vec();
        protected.extend_from_slice(page.get(36..256).checked()?);
        page.get_mut(32..36)
            .checked()?
            .copy_from_slice(&crc32(&protected).to_le_bytes());
        Ok(())
    }

    /// Rewrites `generation` on `copy` of `slot` in `flash` and repairs header and linked commit CRCs.
    /// The mutation intentionally bypasses the simulated NOR rules.
    ///
    /// # Errors
    /// Returns an error for an invalid slot or copy, offset overflow or missing page bytes.
    fn set_generation(
        flash: &mut Flash,
        slot: usize,
        copy: usize,
        generation: u64,
    ) -> Result<(), String> {
        check!(slot < usize::from(SLOT_COUNT));
        check!(copy < 2);
        let start = slot
            .checked_mul(SLOT_BYTES)
            .and_then(|base| base.checked_add(copy.checked_mul(COPY_BYTES)?))
            .checked()?;
        let storage = flash
            .bytes
            .get_mut(start..)
            .and_then(|tail| tail.get_mut(..COPY_BYTES))
            .checked()?;
        let (header, trailing) = storage.split_at_mut(PAGE_BYTES);
        let commit = trailing.last_chunk_mut::<PAGE_BYTES>().checked()?;
        header
            .get_mut(16..24)
            .checked()?
            .copy_from_slice(&generation.to_le_bytes());
        fix_page_crc(header)?;
        commit
            .get_mut(12..20)
            .checked()?
            .copy_from_slice(&generation.to_le_bytes());
        commit
            .get_mut(28..32)
            .checked()?
            .copy_from_slice(header.get(32..36).checked()?);
        fix_page_crc(commit)
    }

    /// Host layout must not retain a third full envelope; ARM stack/resource admission is separate.
    ///
    /// # Errors
    /// Returns an error for a host representation as large as retaining a third selected envelope.
    #[test]
    fn slot_metadata_uses_less_storage_than_duplicated_selected_capture() -> Result<(), String> {
        check!(size_of::<SlotInfo>() < size_of::<([Result<StoredCapture, CopyIssue>; 2], Option<StoredCapture>)>());
        Ok(())
    }

    /// Selection follows generation rather than physical order and always resolves to its retained copy state.
    ///
    /// # Errors
    /// Returns an error for incorrect selected metadata, generation order, reset state or stale copy admission.
    #[test]
    fn selected_envelope_stays_coherent_across_copy_order_reset_and_restart() -> Result<(), String> {
        block_on(async {
            let mut flash = Flash::new();
            for slot in 0..SLOT_COUNT {
                let empty = inspect_slot(&mut flash, slot).await.checked()?;
                check_eq!(empty.selected(), None);
                check_eq!(empty.copies(), &[Err(CopyIssue::Empty); 2]);
                let first = save_slot(&mut flash, slot, b"first").await.checked()?;
                let one = inspect_slot(&mut flash, slot).await.checked()?;
                check_eq!(one.selected(), Some(first));
                let second = save_slot(&mut flash, slot, b"second").await.checked()?;
                let two = inspect_slot(&mut flash, slot).await.checked()?;
                check_eq!(two.selected(), Some(second));
                for (copy, generation) in [(0, 50), (1, 51)] {
                    set_generation(&mut flash, usize::from(slot), copy, generation)?;
                    let info = inspect_slot(&mut flash, slot).await.checked()?;
                    let selected = info.selected().checked()?;
                    check_eq!(selected.generation, generation);
                    check_eq!(selected.slot, slot);
                    check_eq!(usize::from(selected.copy), copy);
                    check_eq!(*info.copies().get(copy).checked()?, Ok(selected));
                }
                reset_slot(&mut flash, slot).await.checked()?;
                check_eq!(inspect_slot(&mut flash, slot).await.checked()?.selected(), None);
                let restarted = save_slot(&mut flash, slot, b"restart").await.checked()?;
                check_eq!((restarted.copy, restarted.generation), (0, 1));
                check_eq!(
                    inspect_slot(&mut flash, slot).await.checked()?.selected(),
                    Some(restarted)
                );
                // Earlier immutable results remain snapshots, never live authority over changed storage.
                check_eq!(one.selected(), Some(first));
                check_eq!(two.selected(), Some(second));
                check_eq!(
                    load_copy(&mut flash, second, &mut [0; 16]).await,
                    Err(Error::VerifyFailed)
                );
            }
            Ok(())
        })
    }

    /// Every byte mutation in the newest header/payload/commit rejects that copy and loads the previous committed
    /// bytes.
    ///
    /// # Errors
    /// Returns an error for recovery of the damaged newest copy or loss of the intact prior payload.
    #[test]
    fn corrupted_newest_header_payload_or_commit_falls_back_to_previous() -> Result<(), String> {
        block_on(async {
            let mut baseline = Flash::new();
            check_eq!(save_slot(&mut baseline, 2, b"old").await.checked()?.generation, 1);
            check_eq!(save_slot(&mut baseline, 2, b"new").await.checked()?.generation, 2);
            let start = 2 * SLOT_BYTES + COPY_BYTES;
            let offsets = (0..PAGE_BYTES)
                .chain(PAGE_BYTES..PAGE_BYTES + 3)
                .chain(COPY_BYTES - PAGE_BYTES..COPY_BYTES);
            for offset in offsets {
                let mut flash = baseline.clone();
                *flash.bytes.get_mut(start.checked_add(offset).checked()?).checked()? ^= 1;
                let info = inspect_slot(&mut flash, 2).await.checked()?;
                check_eq!(info.selected().checked()?.generation, 1, "offset {offset}");
                let issue = match offset {
                    8 => CopyIssue::UnsupportedSchema(0),
                    9 => CopyIssue::UnsupportedSchema(257),
                    _ => CopyIssue::Corrupt,
                };
                check_eq!(*info.copies().get(1).checked()?, Err(issue));
                let mut output = [0; 8];
                let saved = load_slot(&mut flash, 2, &mut output).await.checked()?;
                check_eq!(
                    output.get(..usize::try_from(saved.length).checked()?).checked()?,
                    b"old"
                );
            }
            Ok(())
        })
    }

    /// A valid-CRC future journal schema remains reported and blocks replacement without any byte mutation.
    ///
    /// # Errors
    /// Returns an error for a changed schema classification or any mutation after an unsupported version.
    #[test]
    fn unknown_schema_is_reported_and_never_overwritten_even_with_valid_other_copy() -> Result<(), String> {
        block_on(async {
            let mut flash = Flash::new();
            check_eq!(save_slot(&mut flash, 0, b"old").await.checked()?.generation, 1);
            check_eq!(save_slot(&mut flash, 0, b"future").await.checked()?.generation, 2);
            flash
                .bytes
                .get_mut(COPY_BYTES + 8..COPY_BYTES + 10)
                .checked()?
                .copy_from_slice(&2_u16.to_le_bytes());
            fix_page_crc(flash.bytes.get_mut(COPY_BYTES..COPY_BYTES + PAGE_BYTES).checked()?)?;
            check_eq!(
                *inspect_slot(&mut flash, 0).await.checked()?.copies().get(1).checked()?,
                Err(CopyIssue::UnsupportedSchema(2))
            );
            let before = flash.bytes.clone();
            check_eq!(
                save_slot(&mut flash, 0, b"replacement").await,
                Err(Error::UnsupportedSchema(2))
            );
            check_eq!(flash.bytes, before);
            Ok(())
        })
    }

    /// Equal generations are ambiguous; maximum generation stays readable but refuses replacement without mutation.
    ///
    /// # Errors
    /// Returns an error if the journal accepts an ambiguous or exhausted generation or writes after rejection.
    #[test]
    fn equal_generations_and_overflow_are_refused_without_mutation() -> Result<(), String> {
        block_on(async {
            let mut flash = Flash::new();
            check_eq!(save_slot(&mut flash, 0, b"first").await.checked()?.generation, 1);
            check_eq!(save_slot(&mut flash, 0, b"second").await.checked()?.generation, 2);
            set_generation(&mut flash, 0, 0, 2)?;
            let before = flash.bytes.clone();
            check_eq!(inspect_slot(&mut flash, 0).await, Err(Error::AmbiguousGeneration));
            check_eq!(
                load_slot(&mut flash, 0, &mut [0; 20]).await,
                Err(Error::AmbiguousGeneration)
            );
            check_eq!(save_slot(&mut flash, 0, b"next").await, Err(Error::AmbiguousGeneration));
            check_eq!(flash.bytes, before);
            set_generation(&mut flash, 0, 1, u64::MAX)?;
            check_eq!(
                inspect_slot(&mut flash, 0)
                    .await
                    .checked()?
                    .selected()
                    .checked()?
                    .generation,
                u64::MAX
            );
            let exhausted = flash.bytes.clone();
            check_eq!(save_slot(&mut flash, 0, b"next").await, Err(Error::GenerationExhausted));
            check_eq!(flash.bytes, exhausted);
            Ok(())
        })
    }

    /// Nonerased garbage is Corrupt, not Empty, and neither load nor save silently formats a slot lacking a valid copy.
    ///
    /// # Errors
    /// Returns an error for implicit formatting or an incorrect distinction between empty and damaged media.
    #[test]
    fn garbage_is_not_empty_and_no_valid_copy_never_autoformats() -> Result<(), String> {
        block_on(async {
            let mut flash = Flash::new();
            check_eq!(load_slot(&mut flash, 0, &mut [0; 10]).await, Err(Error::Empty));
            *flash.bytes.get_mut(PAGE_BYTES + 50).checked()? = 0;
            let info = inspect_slot(&mut flash, 0).await.checked()?;
            check_eq!(info.copies(), &[Err(CopyIssue::Corrupt), Err(CopyIssue::Empty)]);
            check_eq!(load_slot(&mut flash, 0, &mut [0; 10]).await, Err(Error::Corrupt));
            check_eq!(save_slot(&mut flash, 0, b"new").await, Err(Error::Corrupt));
            check_eq!(flash.writes, 0);
            Ok(())
        })
    }

    /// Readback verification catches silent erase/program failures and retains the previous committed generation.
    ///
    /// # Errors
    /// Returns an error for a missed readback failure or loss of the previous committed generation.
    #[test]
    fn silent_erase_and_program_failures_never_commit_unverified_data() -> Result<(), String> {
        block_on(async {
            let mut baseline = Flash::new();
            check_eq!(save_slot(&mut baseline, 0, b"first").await.checked()?.generation, 1);
            check_eq!(save_slot(&mut baseline, 0, b"second").await.checked()?.generation, 2);
            for bad_erase in [false, true] {
                let mut flash = baseline.clone();
                flash.silent_erase = bad_erase;
                flash.silent_program = !bad_erase;
                check_eq!(save_slot(&mut flash, 0, b"third").await, Err(Error::VerifyFailed));
                let info = inspect_slot(&mut flash, 0).await.checked()?;
                check_eq!(info.selected().checked()?.generation, 2);
            }
            Ok(())
        })
    }

    /// CRC-repaired metadata mutations, old commits and relocated copies cannot escape
    /// slot/copy/generation/length/payload binding.
    ///
    /// # Errors
    /// Returns an error if the journal accepts altered metadata, stale commits or copies moved between slots.
    #[test]
    fn metadata_and_commit_are_bound_to_slot_copy_generation_length_and_payload() -> Result<(), String> {
        block_on(async {
            let mut baseline = Flash::new();
            check_eq!(save_slot(&mut baseline, 0, b"first").await.checked()?.generation, 1);
            check_eq!(save_slot(&mut baseline, 0, b"second").await.checked()?.generation, 2);
            for (offset, bytes) in [
                (12, vec![1]),
                (13, vec![0]),
                (16, vec![0; 8]),
                (24, 8193_u32.to_le_bytes().to_vec()),
            ] {
                let mut flash = baseline.clone();
                flash
                    .bytes
                    .get_mut(COPY_BYTES.checked_add(offset).checked()?..)
                    .and_then(|tail| tail.get_mut(..bytes.len()))
                    .checked()?
                    .copy_from_slice(&bytes);
                fix_page_crc(flash.bytes.get_mut(COPY_BYTES..COPY_BYTES + PAGE_BYTES).checked()?)?;
                check_eq!(
                    inspect_slot(&mut flash, 0)
                        .await
                        .checked()?
                        .selected()
                        .checked()?
                        .generation,
                    1
                );
            }
            // A valid old commit is insufficient for the new header and payload.
            let old_commit = baseline
                .bytes
                .get(COPY_BYTES - PAGE_BYTES..COPY_BYTES)
                .checked()?
                .to_vec();
            baseline
                .bytes
                .get_mut(SLOT_BYTES - PAGE_BYTES..SLOT_BYTES)
                .checked()?
                .copy_from_slice(&old_commit);
            check_eq!(
                inspect_slot(&mut baseline, 0)
                    .await
                    .checked()?
                    .selected()
                    .checked()?
                    .generation,
                1
            );
            // Moving complete copies to another numbered slot must not admit them.
            let misplaced = baseline.bytes.get(..COPY_BYTES).checked()?.to_vec();
            baseline
                .bytes
                .get_mut(SLOT_BYTES..SLOT_BYTES + COPY_BYTES)
                .checked()?
                .copy_from_slice(&misplaced);
            check_eq!(inspect_slot(&mut baseline, 1).await.checked()?.selected(), None);
            Ok(())
        })
    }

    /// Explicit reset repairs only its selected damaged slot and restarts generation 1; invalid slots issue no writes.
    ///
    /// # Errors
    /// Returns an error for incorrect generation restart, mutation outside the selected slot or an invalid erase.
    #[test]
    fn explicit_reset_recovers_damaged_slot_and_preserves_other_slots() -> Result<(), String> {
        block_on(async {
            let mut flash = Flash::new();
            for slot in 0..SLOT_COUNT {
                check_eq!(
                    save_slot(&mut flash, slot, &[slot.checked_add(1).checked()?; 400])
                        .await
                        .checked()?
                        .generation,
                    1
                );
            }
            let before = flash.bytes.clone();
            *flash.bytes.get_mut(SLOT_BYTES + 8).checked()? = 2;
            check_eq!(save_slot(&mut flash, 1, b"new").await, Err(Error::UnsupportedSchema(2)));
            reset_slot(&mut flash, 1).await.checked()?;
            check_eq!(
                inspect_slot(&mut flash, 1).await.checked()?.copies(),
                &[Err(CopyIssue::Empty); 2]
            );
            check_eq!(
                flash.bytes.get(..SLOT_BYTES).checked()?,
                before.get(..SLOT_BYTES).checked()?
            );
            check_eq!(
                flash.bytes.get(2 * SLOT_BYTES..).checked()?,
                before.get(2 * SLOT_BYTES..).checked()?
            );
            check_eq!(
                save_slot(&mut flash, 1, b"after explicit reset")
                    .await
                    .checked()?
                    .generation,
                1
            );
            let writes = flash.writes;
            check_eq!(reset_slot(&mut flash, 4).await, Err(Error::InvalidSlot));
            check_eq!(writes, flash.writes);
            Ok(())
        })
    }

    /// Every reset I/O cut/torn erase preserves other slots and needs a fresh explicit reset call to finish.
    ///
    /// # Errors
    /// Returns an error for an undetected reset failure, collateral changes or unsuccessful explicit recovery.
    #[test]
    fn interrupted_explicit_reset_is_local_and_repeat_requires_another_call() -> Result<(), String> {
        block_on(async {
            let mut baseline = Flash::new();
            for slot in 0..SLOT_COUNT {
                check_eq!(
                    save_slot(&mut baseline, slot, &[slot.checked_add(1).checked()?; 400])
                        .await
                        .checked()?
                        .generation,
                    1
                );
                check_eq!(
                    save_slot(&mut baseline, slot, &[slot.checked_add(11).checked()?; 400])
                        .await
                        .checked()?
                        .generation,
                    2
                );
            }
            baseline.calls = 0;
            let mut completed = baseline.clone();
            reset_slot(&mut completed, 2).await.checked()?;
            for cut in 0..completed.calls {
                for tear in [0, 1, 255, 4095, 4096] {
                    let mut flash = baseline.clone();
                    flash.fail_at = Some(cut);
                    flash.tear = tear;
                    check!(matches!(
                        reset_slot(&mut flash, 2).await,
                        Err(Error::Storage(FlashError::Read | FlashError::Erase))
                    ));
                    check_eq!(
                        flash.bytes.get(..2 * SLOT_BYTES).checked()?,
                        baseline.bytes.get(..2 * SLOT_BYTES).checked()?
                    );
                    check_eq!(
                        flash.bytes.get(3 * SLOT_BYTES..).checked()?,
                        baseline.bytes.get(3 * SLOT_BYTES..).checked()?
                    );
                    flash.fail_at = None;
                    reset_slot(&mut flash, 2).await.checked()?;
                    check_eq!(
                        inspect_slot(&mut flash, 2).await.checked()?.copies(),
                        &[Err(CopyIssue::Empty); 2]
                    );
                }
            }
            Ok(())
        })
    }

    /// Header/commit bytes and erased padding match an independently packed Python/zlib fixture.
    ///
    /// # Errors
    /// Returns an error for header or commit byte drift, including non-erased padding.
    #[test]
    fn canonical_envelopes_match_independent_python_zlib_fixture() -> Result<(), String> {
        block_on(async {
            let mut flash = Flash::new();
            check_eq!(save_slot(&mut flash, 0, b"abc").await.checked()?.generation, 1);
            // Independently generated with Python's zlib.crc32, explicit LE fields.
            let expected_header = [
                0x42, 0x4C, 0x45, 0x43, 0x41, 0x50, 0x4A, 0x31, 0x01, 0x00, 0x00, 0x01, 0x00, 0x00, 0xFF, 0xFF, 0x01,
                0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x03, 0x00, 0x00, 0x00, 0xC2, 0x41, 0x24, 0x35, 0x47, 0xBF,
                0xE1, 0xF6,
            ];
            let expected_commit = [
                0x42, 0x4C, 0x45, 0x43, 0x4F, 0x4D, 0x54, 0x31, 0x01, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00,
                0x00, 0x00, 0x00, 0x03, 0x00, 0x00, 0x00, 0xC2, 0x41, 0x24, 0x35, 0x47, 0xBF, 0xE1, 0xF6, 0xF3, 0xD5,
                0xAF, 0xBE,
            ];
            check_eq!(flash.bytes.get(..36).checked()?, &expected_header);
            check_eq!(
                flash
                    .bytes
                    .get(COPY_BYTES - PAGE_BYTES..COPY_BYTES - PAGE_BYTES + 36)
                    .checked()?,
                &expected_commit
            );
            check!(
                flash
                    .bytes
                    .get(36..PAGE_BYTES)
                    .checked()?
                    .iter()
                    .all(|&byte| byte == 255)
            );
            check!(
                flash
                    .bytes
                    .get(COPY_BYTES - PAGE_BYTES + 36..COPY_BYTES)
                    .checked()?
                    .iter()
                    .all(|&byte| byte == 255)
            );
            Ok(())
        })
    }

    /// CRC32 matches the standard ISO-HDLC check vector plus empty and independent sentence vectors.
    ///
    /// # Errors
    /// Returns an error for a checksum different from any independent reference vector.
    #[test]
    fn crc_matches_published_iso_hdlc_check_and_empty_vector() -> Result<(), String> {
        check_eq!(crc32(b"123456789"), 0xCBF4_3926);
        check_eq!(crc32(b""), 0);
        check_eq!(crc32(b"The quick brown fox jumps over the lazy dog"), 0x414F_A339);
        Ok(())
    }

    /// Four slots independently alternate copies and load the newest exact payload after replacement.
    ///
    /// # Errors
    /// Returns an error for copy or generation drift or loading bytes from another slot.
    #[test]
    fn four_slots_keep_independent_payloads_across_alternating_commits() -> Result<(), String> {
        block_on(async {
            let mut flash = Flash::new();
            for slot in 0..SLOT_COUNT {
                check_eq!(inspect_slot(&mut flash, slot).await.checked()?.selected(), None);
                let initial = save_slot(&mut flash, slot, &[slot; 300]).await.checked()?;
                check_eq!(
                    (initial.slot, initial.copy, initial.generation, initial.length),
                    (slot, 0, 1, 300)
                );
                let replacement = save_slot(&mut flash, slot, &[slot.checked_add(10).checked()?; 257])
                    .await
                    .checked()?;
                check_eq!((replacement.copy, replacement.generation), (1, 2));
            }
            for slot in 0..SLOT_COUNT {
                let mut data = [0; 300];
                let stored = load_slot(&mut flash, slot, &mut data).await.checked()?;
                check_eq!(
                    data.get(..usize::try_from(stored.length).checked()?).checked()?,
                    &[slot.checked_add(10).checked()?; 257]
                );
            }
            Ok(())
        })
    }

    /// Exhaustive operation cuts and representative torn prefixes always recover the previous or fully committed new
    /// generation.
    ///
    /// # Errors
    /// Returns an error for undetected faults, loss of a committed generation or recovery of torn bytes.
    #[test]
    fn every_storage_failure_or_torn_mutation_keeps_a_committed_generation() -> Result<(), String> {
        block_on(async {
            let mut initial = Flash::new();
            check_eq!(save_slot(&mut initial, 1, b"original").await.checked()?.generation, 1);
            check_eq!(save_slot(&mut initial, 1, b"previous").await.checked()?.generation, 2);
            initial.calls = 0;
            let payload = vec![0x5A; 777];
            let mut complete = initial.clone();
            check_eq!(save_slot(&mut complete, 1, &payload).await.checked()?.generation, 3);
            for cut in 0..complete.calls {
                for tear in [0, 1, 127, 256, 4095, 4096] {
                    let mut flash = initial.clone();
                    flash.fail_at = Some(cut);
                    flash.tear = tear;
                    check!(
                        matches!(
                            save_slot(&mut flash, 1, &payload).await,
                            Err(Error::Storage(
                                FlashError::Read | FlashError::Erase | FlashError::Program
                            ))
                        ),
                        "cut {cut}"
                    );
                    flash.fail_at = None;
                    let mut data = [0; 1024];
                    let selected = load_slot(&mut flash, 1, &mut data).await.checked()?;
                    if selected.generation == 2 {
                        check_eq!(
                            data.get(..usize::try_from(selected.length).checked()?).checked()?,
                            b"previous"
                        );
                    } else {
                        check_eq!(selected.generation, 3);
                        check_eq!(
                            data.get(..usize::try_from(selected.length).checked()?).checked()?,
                            &payload
                        );
                    }
                }
            }
            Ok(())
        })
    }

    /// Every first-save cut leaves only erased, reset-required or fully committed evidence, preserving other slots.
    ///
    /// # Errors
    /// Returns an error for invalid first-save outcomes, collateral writes or missing recovery cases.
    #[test]
    fn first_save_failure_never_admits_partial_payload_or_silently_repairs_a_torn_copy() -> Result<(), String> {
        block_on(async {
            let mut initial = Flash::new();
            for slot in [0, 2, 3] {
                check_eq!(
                    save_slot(&mut initial, slot, &[slot.checked_add(1).checked()?; 300])
                        .await
                        .checked()?
                        .generation,
                    1
                );
            }
            initial.calls = 0;
            let payload = vec![0x5A; 777];
            let mut completed = initial.clone();
            check_eq!(save_slot(&mut completed, 1, &payload).await.checked()?.generation, 1);
            let mut outcomes = [false; 3];
            for cut in 0..completed.calls {
                for tear in [0, 1, 127, 255, 256, 4095, 4096] {
                    let mut flash = initial.clone();
                    flash.fail_at = Some(cut);
                    flash.tear = tear;
                    check!(
                        matches!(
                            save_slot(&mut flash, 1, &payload).await,
                            Err(Error::Storage(
                                FlashError::Read | FlashError::Erase | FlashError::Program
                            ))
                        ),
                        "cut {cut}, tear {tear}"
                    );
                    flash.fail_at = None;
                    check_eq!(
                        flash.bytes.get(..SLOT_BYTES).checked()?,
                        initial.bytes.get(..SLOT_BYTES).checked()?
                    );
                    check_eq!(
                        flash.bytes.get(2 * SLOT_BYTES..).checked()?,
                        initial.bytes.get(2 * SLOT_BYTES..).checked()?
                    );
                    let mut recovered = [0; 1024];
                    match load_slot(&mut flash, 1, &mut recovered).await {
                        Ok(meta) => {
                            *outcomes.get_mut(2).checked()? = true;
                            check_eq!((meta.slot, meta.copy, meta.generation), (1, 0, 1));
                            check_eq!(
                                recovered.get(..usize::try_from(meta.length).checked()?).checked()?,
                                &payload
                            );
                        }
                        Err(Error::Empty) => {
                            *outcomes.first_mut().checked()? = true;
                            check_eq!(
                                inspect_slot(&mut flash, 1).await.checked()?.copies(),
                                &[Err(CopyIssue::Empty); 2]
                            );
                        }
                        Err(Error::Corrupt) => {
                            *outcomes.get_mut(1).checked()? = true;
                            let before = flash.bytes.clone();
                            let writes = flash.writes;
                            check_eq!(save_slot(&mut flash, 1, &payload).await, Err(Error::Corrupt));
                            check_eq!(flash.writes, writes, "ordinary retry must not repair torn first save");
                            check_eq!(flash.bytes, before);
                            reset_slot(&mut flash, 1).await.checked()?;
                            check_eq!(save_slot(&mut flash, 1, &payload).await.checked()?.generation, 1);
                        }
                        Err(other) => {
                            return Err(format!(
                                "unexpected first-save outcome at cut {cut}, tear {tear}: {other:?}"
                            ));
                        }
                    }
                }
            }
            check_eq!(outcomes, [true; 3], "exercise empty, torn and committed outcomes");
            Ok(())
        })
    }

    /// Invalid slots/lengths and short destinations issue no writes; the exact maximum payload round-trips.
    ///
    /// # Errors
    /// Returns an error for incorrect boundary rejection, writes on failure or a truncated maximum payload.
    #[test]
    fn rejects_invalid_slots_lengths_and_short_destination_without_writes() -> Result<(), String> {
        block_on(async {
            let mut flash = Flash::new();
            check_eq!(save_slot(&mut flash, 4, b"x").await, Err(Error::InvalidSlot));
            check_eq!(inspect_slot(&mut flash, 255).await, Err(Error::InvalidSlot));
            check_eq!(save_slot(&mut flash, 0, b"").await, Err(Error::InvalidLength));
            check_eq!(
                save_slot(&mut flash, 0, &vec![0; PAYLOAD_MAX + 1]).await,
                Err(Error::InvalidLength)
            );
            check_eq!(flash.writes, 0);
            check_eq!(
                save_slot(&mut flash, 0, &[42; PAYLOAD_MAX]).await.checked()?.generation,
                1
            );
            let writes = flash.writes;
            check_eq!(load_slot(&mut flash, 0, &mut [0; 1]).await, Err(Error::BufferTooSmall));
            check_eq!(flash.writes, writes);
            let mut output = vec![0; PAYLOAD_MAX];
            check_eq!(load_slot(&mut flash, 0, &mut output).await.checked()?.generation, 1);
            check_eq!(output, vec![42; PAYLOAD_MAX]);
            Ok(())
        })
    }

    use dashboard_core::discovery::{capture_ui as ui, *};
    /// Returns an encoded pending inspection at 12 ms after boot with synthetic build metadata.
    ///
    /// # Errors
    /// Reports failure to start an inspection or encode the bounded fixture.
    fn evidence() -> Result<Vec<u8>, String> {
        let mut scanner = Probe::new();
        scanner.state_mut().catalog.observe(Advertisement::new(
            Peer {
                address: [1; 6],
                random: false,
            },
            ReportKind::Connectable,
            -50,
            &[],
            10,
        ));
        check!(matches!(
            scanner.input(Input::Click, 11).map(|request| request.action),
            Some(Action::Inspect(_))
        ));
        let mut out = vec![0; 8192];
        let length = capture::encode(
            &scanner,
            capture::BuildIdentity {
                source_digest: [1; 32],
                cpu_hz: 150_000_000,
                spi_hz: 75_000_000,
                profile: capture::BuildProfile::Stock,
                source_identity_available: true,
            },
            12,
            &mut out,
        )
        .checked()?;
        out.truncate(length);
        Ok(out)
    }
    /// Future payload schema in either copy blocks save, while admission loads the supported sibling independently of
    /// raw newest selection.
    ///
    /// # Errors
    /// Returns an error for an unsafe replacement or a label or load taken from the unsupported copy.
    #[test]
    fn future_payload_in_either_copy_blocks_save_but_loads_supported_copy() -> Result<(), String> {
        block_on(async {
            for future_first in [false, true] {
                let mut flash = Flash::new();
                let current = evidence()?;
                let mut future = current.clone();
                future
                    .get_mut(8..10)
                    .checked()?
                    .copy_from_slice(&u16::MAX.to_le_bytes());
                check_eq!(
                    save_slot(&mut flash, 0, if future_first { &future } else { &current })
                        .await
                        .checked()?
                        .generation,
                    1
                );
                check_eq!(
                    save_slot(&mut flash, 0, if future_first { &current } else { &future })
                        .await
                        .checked()?
                        .generation,
                    2
                );
                check_eq!(
                    admission::inspect(&mut flash, 0).await.checked()?.slot(),
                    ui::Slot::SavedBlocked {
                        generation: if future_first { 2 } else { 1 }
                    }
                );
                let before = flash.bytes.clone();
                let writes = flash.writes;
                check!(matches!(
                    admission::save(&mut flash, &mut capture::Decoder::new(), 0, &current, true).await,
                    Err(admission::Error::Unsupported)
                ));
                check_eq!(flash.writes, writes);
                check_eq!(flash.bytes, before);
                let mut out = vec![0; 8192];
                let (slot, identity) =
                    admission::directory_entry(&mut flash, &mut capture::Decoder::new(), 0, &mut out)
                        .await
                        .checked()?;
                check!(matches!(slot, ui::Slot::SavedBlocked { generation: _ }));
                check_eq!(identity.checked()?.peer.address, [1; 6]);
                let meta = admission::load(&mut flash, 0, &mut out).await.checked()?;
                check_eq!(out.get(..usize::try_from(meta.length).checked()?).checked()?, &current);
                let raw = load_slot(&mut flash, 0, &mut out).await.checked()?;
                check_eq!(
                    out.get(..usize::try_from(raw.length).checked()?).checked()?,
                    if future_first { &current } else { &future }
                );
            }
            Ok(())
        })
    }
    /// Future/malformed payloads require explicit reset and cannot be replaced merely by setting overwrite true.
    ///
    /// # Errors
    /// Returns an error for mutation of an unsupported slot or inability to save after an explicit reset.
    #[test]
    fn future_or_malformed_payload_requires_reset_without_mutation() -> Result<(), String> {
        block_on(async {
            let mut future = evidence()?;
            future
                .get_mut(8..10)
                .checked()?
                .copy_from_slice(&u16::MAX.to_le_bytes());
            let mut wrong = evidence()?;
            *wrong.first_mut().checked()? = 0;
            for bad in [
                future,
                wrong,
                b"BLECAP01".to_vec(),
                vec![1],
                evidence()?.get(..23).checked()?.to_vec(),
            ] {
                let mut flash = Flash::new();
                check_eq!(save_slot(&mut flash, 1, &bad).await.checked()?.generation, 1);
                check!(matches!(
                    admission::inspect(&mut flash, 1).await.checked()?.slot(),
                    ui::Slot::Unsupported | ui::Slot::Corrupt
                ));
                let writes = flash.writes;
                let before = flash.bytes.clone();
                for overwrite in [true, false] {
                    check!(
                        admission::save(&mut flash, &mut capture::Decoder::new(), 1, &evidence()?, overwrite)
                            .await
                            .is_err()
                    );
                }
                check_eq!(flash.writes, writes);
                check_eq!(flash.bytes, before);
                reset_slot(&mut flash, 1).await.checked()?;
                check_eq!(
                    admission::save(&mut flash, &mut capture::Decoder::new(), 1, &evidence()?, false)
                        .await
                        .checked()?
                        .generation,
                    1
                );
            }
            Ok(())
        })
    }
    /// Every admission read failure prevents all storage mutation before overwrite can begin.
    ///
    /// # Errors
    /// Returns an error for a successful overwrite or changed bytes following a failed admission read.
    #[test]
    fn payload_admission_read_failures_never_mutate() -> Result<(), String> {
        block_on(async {
            let mut initial = Flash::new();
            check_eq!(save_slot(&mut initial, 0, &evidence()?).await.checked()?.generation, 1);
            check_eq!(save_slot(&mut initial, 0, &evidence()?).await.checked()?.generation, 2);
            initial.calls = 0;
            let mut counted = initial.clone();
            check_eq!(
                admission::inspect(&mut counted, 0).await.checked()?.slot(),
                ui::Slot::Saved { generation: 2 }
            );
            check!(counted.calls > 0, "overwrite admission requires an inspection");
            for cut in 0..counted.calls {
                let mut flash = initial.clone();
                flash.fail_at = Some(cut);
                let writes = flash.writes;
                check!(
                    matches!(
                        admission::save(&mut flash, &mut capture::Decoder::new(), 0, &evidence()?, true).await,
                        Err(admission::Error::Journal(Error::Storage(FlashError::Read)))
                    ),
                    "cut {cut}"
                );
                check_eq!(flash.writes, writes, "cut {cut}");
                check_eq!(flash.bytes, initial.bytes);
            }
            Ok(())
        })
    }
    /// Save rechecks emptiness immediately; a now-occupied slot requires explicit overwrite before generation 2 can
    /// commit.
    ///
    /// # Errors
    /// Returns an error for a missed occupancy change or incorrect generation after a confirmed overwrite.
    #[test]
    fn admitted_save_rechecks_empty_and_accepts_explicit_overwrite() -> Result<(), String> {
        block_on(async {
            let mut flash = Flash::new();
            let data = evidence()?;
            check_eq!(
                admission::save(&mut flash, &mut capture::Decoder::new(), 3, &data, false)
                    .await
                    .checked()?
                    .generation,
                1
            );
            let writes = flash.writes;
            check!(matches!(
                admission::save(&mut flash, &mut capture::Decoder::new(), 3, &data, false).await,
                Err(admission::Error::Changed)
            ));
            check_eq!(flash.writes, writes);
            check_eq!(
                admission::save(&mut flash, &mut capture::Decoder::new(), 3, &data, true)
                    .await
                    .checked()?
                    .generation,
                2
            );
            check_eq!(
                admission::inspect(&mut flash, 3).await.checked()?.slot(),
                ui::Slot::Saved { generation: 2 }
            );
            Ok(())
        })
    }
    /// Copy reads reject forged slot/copy/generation/length metadata and prefixes exceeding one page.
    ///
    /// # Errors
    /// Returns an error for false rejection of the original header or acceptance of a forged read.
    #[test]
    fn checked_copy_reads_reject_forged_metadata_and_oversized_prefix() -> Result<(), String> {
        block_on(async {
            let mut flash = Flash::new();
            let meta = save_slot(&mut flash, 0, &evidence()?).await.checked()?;
            let mut prefix = [0; 24];
            read_prefix(&mut flash, meta, &mut prefix).await.checked()?;
            capture::check_header(&prefix, usize::try_from(meta.length).checked()?).checked()?;
            for forged in [
                StoredCapture { slot: 4, ..meta },
                StoredCapture { copy: 2, ..meta },
                StoredCapture {
                    length: u32::MAX,
                    ..meta
                },
                StoredCapture { generation: 2, ..meta },
            ] {
                check!(read_prefix(&mut flash, forged, &mut prefix).await.is_err());
                check!(load_copy(&mut flash, forged, &mut [0; 8192]).await.is_err());
            }
            check!(read_prefix(&mut flash, meta, &mut [0; 257]).await.is_err());
            Ok(())
        })
    }
    /// Malformed inactive payload protects both copies from replacement while the supported current copy remains
    /// readable.
    ///
    /// # Errors
    /// Returns an error for mutation despite an invalid sibling, lost current identity or incorrect slot state.
    #[test]
    fn malformed_inactive_payload_blocks_save_without_hiding_current_copy() -> Result<(), String> {
        block_on(async {
            let current = evidence()?;
            let mut bad_crc = current.clone();
            *bad_crc.get_mut(20).checked()? ^= 1;
            let mut bad_length = current.clone();
            bad_length
                .get_mut(10..12)
                .checked()?
                .copy_from_slice(&24_u16.to_le_bytes());
            let crc = crc32(bad_length.get(..20).checked()?);
            bad_length
                .get_mut(20..24)
                .checked()?
                .copy_from_slice(&crc.to_le_bytes());
            for bad in [vec![0; 24], current.get(..23).checked()?.to_vec(), bad_crc, bad_length] {
                let mut flash = Flash::new();
                check_eq!(save_slot(&mut flash, 0, &bad).await.checked()?.generation, 1);
                check_eq!(save_slot(&mut flash, 0, &current).await.checked()?.generation, 2);
                check_eq!(
                    admission::inspect(&mut flash, 0).await.checked()?.slot(),
                    ui::Slot::SavedBlocked { generation: 2 }
                );
                let before = flash.bytes.clone();
                let writes = flash.writes;
                check!(matches!(
                    admission::save(&mut flash, &mut capture::Decoder::new(), 0, &current, true).await,
                    Err(admission::Error::Corrupt)
                ));
                check_eq!(flash.writes, writes);
                check_eq!(flash.bytes, before);
            }
            Ok(())
        })
    }
}
