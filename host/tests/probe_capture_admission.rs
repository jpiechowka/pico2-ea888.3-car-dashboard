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
//! Saved-slot labels must pass the same journal and full payload admission as a load.
#[path = "../../firmware/ble-probe/src/capture_admission.rs"]
pub mod admission;
#[cfg(test)]
#[path = "probe_capture/archive_crc.rs"]
pub mod archive_crc;
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;
#[cfg(test)]
#[path = "probe_capture/nor.rs"]
pub mod nor;
#[cfg(test)]
mod tests {
    //! Verify full slot decoding, label isolation and replacement policy under injected failures.
    use dashboard_core::discovery::capture_ui::Slot;
    use dashboard_core::discovery::{capture_store as journal, *};
    use embassy_futures::block_on;

    use super::admission;
    use super::archive_crc::fix_crc;
    use super::checks::{Checked as _, check, check_eq};
    use super::nor::{Flash, FlashError};

    /// Returns encoded selected-peer evidence for display-order `address`, address-type `random` and AD `name` bytes.
    /// Uses a fixed stock build and capture time 12 ms.
    ///
    /// # Errors
    /// Reports an overlong AD name, failed selection or rejected capture.
    fn evidence(
        address: [u8; 6],
        random: bool,
        name: &[u8],
    ) -> Result<Vec<u8>, String> {
        let mut probe = Probe::new();
        let mut packet = vec![u8::try_from(name.len().checked_add(1).checked()?).checked()?, 9];
        packet.extend_from_slice(name);
        probe.state_mut().catalog.observe(Advertisement::new(
            Peer { address, random },
            ReportKind::Connectable,
            -50,
            &packet,
            10,
        ));
        check!(matches!(
            probe.input(Input::Click, 11).map(|request| request.action),
            Some(Action::Inspect(_))
        ));
        let mut bytes = vec![0; journal::PAYLOAD_MAX];
        let length = capture::encode(
            &probe,
            capture::BuildIdentity {
                source_digest: [1; 32],
                source_identity_available: true,
                cpu_hz: 150_000_000,
                spi_hz: 37_500_000,
                profile: capture::BuildProfile::Stock,
            },
            12,
            &mut bytes,
        )
        .checked()?;
        bytes.truncate(length);
        Ok(bytes)
    }

    /// Returns owned capture `bytes` with version set to `u16::MAX`, leaving checksums unchanged.
    /// Version rejection intentionally precedes checksum validation.
    ///
    /// # Errors
    /// Reports a missing two-byte schema field.
    fn future(mut bytes: Vec<u8>) -> Result<Vec<u8>, String> {
        bytes.get_mut(8..10).checked()?.copy_from_slice(&u16::MAX.to_le_bytes());
        Ok(bytes)
    }

    /// Returns capture `bytes` with zero CPU Hz and recomputed body/header CRCs.
    ///
    /// # Errors
    /// Reports short input or a mutation that fails to isolate semantic rejection.
    fn malformed_body(mut bytes: Vec<u8>) -> Result<Vec<u8>, String> {
        // CPU Hz follows the frozen 24-byte header and 32-byte source digest.
        // A zero clock passes checksums/header admission but fails semantic decoding.
        bytes.get_mut(56..60).checked()?.fill(0);
        fix_crc(&mut bytes)?;
        capture::check_header(bytes.get(..24).checked()?, bytes.len()).checked()?;
        check!(matches!(
            capture::Decoder::new().decode(&bytes),
            Err(capture::CaptureError::InvalidData)
        ));
        Ok(bytes)
    }

    /// Directory reads reuse scratch/decoder without leaking another slot's name and perform no writes.
    ///
    /// # Errors
    /// Returns an error for missing identities, stale labels, changed slot states or writes during a directory scan.
    #[test]
    fn directory_reuses_one_buffer_without_borrowing_identity_from_another_slot() -> Result<(), String> {
        block_on(async {
            let mut flash = Flash::new();
            let mut decoder = capture::Decoder::new();
            let mut bytes = [0; journal::PAYLOAD_MAX];
            let first = evidence([0xC0, 0x12, 0x34, 0x56, 0x78, 0x9A], true, b"NEEWER-TL21C")?;
            check_eq!(
                admission::save(&mut flash, &mut decoder, 0, &first, false)
                    .await
                    .checked()?
                    .generation,
                1
            );
            check_eq!(
                journal::save_slot(&mut flash, 2, &malformed_body(evidence([2; 6], false, b"Bad")?)?)
                    .await
                    .checked()?
                    .generation,
                1
            );
            check_eq!(
                admission::save(&mut flash, &mut decoder, 3, &evidence([4; 6], false, b"")?, false)
                    .await
                    .checked()?
                    .generation,
                1
            );
            let before = flash.bytes.clone();
            let writes = flash.writes;

            let (slot, maybe_label) = admission::directory_entry(&mut flash, &mut decoder, 0, &mut bytes)
                .await
                .checked()?;
            check_eq!(slot, Slot::Saved { generation: 1 });
            let label = maybe_label.checked()?;
            check_eq!(label.name.as_slice(), b"NEEWER-TL21C");
            check_eq!(
                label.peer,
                Peer {
                    address: [0xC0, 0x12, 0x34, 0x56, 0x78, 0x9A],
                    random: true
                }
            );
            check_eq!(
                admission::directory_entry(&mut flash, &mut decoder, 1, &mut bytes)
                    .await
                    .checked()?,
                (Slot::Empty, None)
            );
            check!(matches!(
                admission::directory_entry(&mut flash, &mut decoder, 2, &mut bytes).await,
                Err(admission::Error::Corrupt)
            ));
            let (unnamed_slot, unlabelled) = admission::directory_entry(&mut flash, &mut decoder, 3, &mut bytes)
                .await
                .checked()?;
            check_eq!(unnamed_slot, Slot::Saved { generation: 1 });
            let unnamed_label = unlabelled.checked()?;
            check_eq!(unnamed_label.name.as_slice(), b"");
            check_eq!(
                unnamed_label.peer,
                Peer {
                    address: [4; 6],
                    random: false
                }
            );
            check_eq!(flash.writes, writes);
            check_eq!(flash.bytes, before);
            Ok(())
        })
    }

    /// A supported copy supplies its own label while an unknown sibling blocks overwrite in either generation order.
    ///
    /// # Errors
    /// Returns an error for selection of the unknown sibling or replacement of a protected copy.
    #[test]
    fn label_uses_selected_supported_generation_when_a_future_sibling_blocks_replacement() -> Result<(), String> {
        block_on(async {
            for future_first in [false, true] {
                let mut flash = Flash::new();
                let mut decoder = capture::Decoder::new();
                let mut bytes = [0; journal::PAYLOAD_MAX];
                let supported = evidence([7; 6], true, b"Supported")?;
                let unknown = future(evidence([9; 6], false, b"Must not appear")?)?;
                for payload in if future_first {
                    [&unknown, &supported]
                } else {
                    [&supported, &unknown]
                } {
                    check_eq!(
                        journal::save_slot(&mut flash, 1, payload).await.checked()?.payload_crc,
                        journal::crc32(payload)
                    );
                }
                let before = flash.bytes.clone();
                let writes = flash.writes;
                let (slot, maybe_label) = admission::directory_entry(&mut flash, &mut decoder, 1, &mut bytes)
                    .await
                    .checked()?;
                check_eq!(
                    slot,
                    Slot::SavedBlocked {
                        generation: if future_first { 2 } else { 1 }
                    }
                );
                let label = maybe_label.checked()?;
                check_eq!(label.name.as_slice(), b"Supported");
                check_eq!(
                    label.peer,
                    Peer {
                        address: [7; 6],
                        random: true
                    }
                );
                check!(matches!(
                    admission::save(&mut flash, &mut decoder, 1, &supported, true).await,
                    Err(admission::Error::Unsupported)
                ));
                check_eq!(flash.writes, writes);
                check_eq!(flash.bytes, before);
                let loaded = admission::load(&mut flash, 1, &mut bytes).await.checked()?;
                check_eq!(
                    bytes.get(..usize::try_from(loaded.length).checked()?).checked()?,
                    &supported
                );
            }
            Ok(())
        })
    }

    /// Future, semantically corrupt, CRC-damaged and out-of-range slots cannot publish a stale decoder identity.
    ///
    /// # Errors
    /// Returns an error for publication of stale metadata or acceptance of a broken or out-of-range slot.
    #[test]
    fn no_label_is_published_for_future_corrupt_or_unreadable_copies() -> Result<(), String> {
        block_on(async {
            let mut flash = Flash::new();
            let good = evidence([1; 6], true, b"Earlier label")?;
            let mut decoder = capture::Decoder::new();
            check_eq!(decoder.decode(&good).checked()?.metadata().peer.address, [1; 6]);
            let mut bytes = [0; journal::PAYLOAD_MAX];
            check_eq!(
                journal::save_slot(&mut flash, 0, &future(good.clone())?)
                    .await
                    .checked()?
                    .generation,
                1
            );
            check_eq!(
                journal::save_slot(&mut flash, 1, &malformed_body(good.clone())?)
                    .await
                    .checked()?
                    .generation,
                1
            );
            check_eq!(journal::save_slot(&mut flash, 2, &good).await.checked()?.generation, 1);
            *flash
                .bytes
                .get_mut(journal::SLOT_BYTES * 2 + journal::PAGE_BYTES + 30)
                .checked()? ^= 1;
            check_eq!(
                admission::directory_entry(&mut flash, &mut decoder, 0, &mut bytes)
                    .await
                    .checked()?,
                (Slot::Unsupported, None)
            );
            check!(matches!(
                admission::directory_entry(&mut flash, &mut decoder, 1, &mut bytes).await,
                Err(admission::Error::Corrupt)
            ));
            check_eq!(
                admission::directory_entry(&mut flash, &mut decoder, 2, &mut bytes)
                    .await
                    .checked()?,
                (Slot::Corrupt, None)
            );
            check!(
                admission::directory_entry(&mut flash, &mut decoder, 4, &mut bytes)
                    .await
                    .is_err()
            );
            Ok(())
        })
    }

    /// Two committed copies of unequal lengths retain old-format protection and
    /// preserve the exact number of verified journal reads, including partial pages.
    ///
    /// # Errors
    /// Returns an error for an incorrect generation, read budget, accidental write or changed payload.
    #[test]
    fn directory_header_checks_are_bounded_by_committed_payload_pages() -> Result<(), String> {
        block_on(async {
            let mut flash = Flash::new();
            let supported = evidence([1; 6], false, b"Old")?;
            let mut newer = future(evidence([2; 6], true, b"New")?)?;
            newer.resize(journal::PAYLOAD_MAX, 0xAD);
            for bytes in [&supported, &newer] {
                let saved = journal::save_slot(&mut flash, 0, bytes).await.checked()?;
                check_eq!(usize::try_from(saved.length).checked()?, bytes.len());
            }
            let writes = flash.writes;
            flash.calls = 0;
            let slot = admission::inspect(&mut flash, 0).await.checked()?;
            check_eq!(slot.slot(), Slot::SavedBlocked { generation: 1 });
            let payload_pages = supported
                .len()
                .div_ceil(journal::PAGE_BYTES)
                .checked_add(newer.len().div_ceil(journal::PAGE_BYTES))
                .checked()?;
            let inspection = payload_pages.checked_add(4).checked()?;
            check_eq!(flash.calls, inspection);
            check_eq!(flash.writes, writes);
            Ok(())
        })
    }

    /// Opaque prefixes may span a partial page. A late CRC or read failure must
    /// suppress a previously copied header, even if the other copy remains valid.
    ///
    /// # Errors
    /// Returns an error for an incorrect prefix, invalid copy acceptance or unexpected write.
    #[test]
    fn verified_prefixes_match_physical_copies_or_stay_empty_on_failure() -> Result<(), String> {
        block_on(async {
            let mut flash = Flash::new();
            let first = journal::save_slot(&mut flash, 0, &[9, 8, 7]).await.checked()?;
            let second = journal::save_slot(&mut flash, 0, &[0xAB; 513]).await.checked()?;
            let writes = flash.writes;
            let (_, prefixes) = journal::inspect_slot_with_prefixes::<_, 4>(&mut flash, 0)
                .await
                .checked()?;
            check_eq!(prefixes.get(usize::from(first.copy)), Some(&[9, 8, 7, 0]));
            check_eq!(prefixes.get(usize::from(second.copy)), Some(&[0xAB; 4]));
            let offset = usize::from(second.copy)
                .checked_mul(journal::COPY_BYTES)
                .checked()?
                .checked_add(journal::PAGE_BYTES)
                .checked()?
                .checked_add(512)
                .checked()?;
            *flash.bytes.get_mut(offset).checked()? ^= 1;
            let (info, invalid) = journal::inspect_slot_with_prefixes::<_, 4>(&mut flash, 0)
                .await
                .checked()?;
            check_eq!(info.selected(), Some(first));
            check_eq!(invalid.get(usize::from(second.copy)), Some(&[0; 4]));
            check_eq!(invalid.get(usize::from(first.copy)), Some(&[9, 8, 7, 0]));
            check!(matches!(
                journal::inspect_slot_with_prefixes::<_, 257>(&mut flash, 0).await,
                Err(journal::Error::InvalidLength)
            ));
            check_eq!(flash.writes, writes);
            Ok(())
        })
    }

    /// Failure at every directory read boundary returns no identity and leaves all flash bytes/writes unchanged.
    ///
    /// # Errors
    /// Reports a successful read at an injected fault or any mutation during the failed scan.
    #[test]
    fn each_directory_read_failure_returns_no_identity_and_performs_no_writes() -> Result<(), String> {
        block_on(async {
            let mut initial = Flash::new();
            check_eq!(
                journal::save_slot(&mut initial, 0, &evidence([1; 6], true, b"Older")?)
                    .await
                    .checked()?
                    .generation,
                1
            );
            check_eq!(
                journal::save_slot(&mut initial, 0, &evidence([2; 6], false, b"Latest")?)
                    .await
                    .checked()?
                    .generation,
                2
            );
            initial.calls = 0;
            let mut counted = initial.clone();
            let mut decoder = capture::Decoder::new();
            let mut bytes = [0; journal::PAYLOAD_MAX];
            let (_, label) = admission::directory_entry(&mut counted, &mut decoder, 0, &mut bytes)
                .await
                .checked()?;
            check_eq!(label.checked()?.name.as_slice(), b"Latest");
            check!(counted.calls > 0, "directory scan must read storage");
            for cut in 0..counted.calls {
                let mut flash = initial.clone();
                flash.fail_at = Some(cut);
                check!(
                    matches!(
                        admission::directory_entry(&mut flash, &mut decoder, 0, &mut bytes).await,
                        Err(admission::Error::Journal(journal::Error::Storage(FlashError::Read)))
                    ),
                    "read {cut}"
                );
                check_eq!(flash.writes, initial.writes, "read {cut}");
                check_eq!(flash.bytes, initial.bytes, "read {cut}");
            }
            Ok(())
        })
    }

    /// Identity changes only after admitted overwrite commits a newer payload; reset returns an empty unlabeled slot.
    ///
    /// # Errors
    /// Reports changed overwrite authorization, generation, identity or reset state.
    #[test]
    fn reset_and_save_replace_identity_only_from_new_committed_payload() -> Result<(), String> {
        block_on(async {
            let mut flash = Flash::new();
            let mut decoder = capture::Decoder::new();
            let mut bytes = [0; journal::PAYLOAD_MAX];
            let old = evidence([1; 6], true, b"Old")?;
            let new = evidence([2; 6], false, b"New")?;
            check_eq!(
                admission::save(&mut flash, &mut decoder, 0, &old, false)
                    .await
                    .checked()?
                    .generation,
                1
            );
            check!(matches!(
                admission::save(&mut flash, &mut decoder, 0, &new, false).await,
                Err(admission::Error::Changed)
            ));
            check_eq!(
                admission::directory_entry(&mut flash, &mut decoder, 0, &mut bytes)
                    .await
                    .checked()?
                    .1
                    .checked()?
                    .name
                    .as_slice(),
                b"Old"
            );
            check_eq!(
                admission::save(&mut flash, &mut decoder, 0, &new, true)
                    .await
                    .checked()?
                    .generation,
                2
            );
            let (slot, maybe_label) = admission::directory_entry(&mut flash, &mut decoder, 0, &mut bytes)
                .await
                .checked()?;
            check_eq!(slot, Slot::Saved { generation: 2 });
            check_eq!(maybe_label.checked()?.name.as_slice(), b"New");
            journal::reset_slot(&mut flash, 0).await.checked()?;
            check_eq!(
                admission::directory_entry(&mut flash, &mut decoder, 0, &mut bytes)
                    .await
                    .checked()?,
                (Slot::Empty, None)
            );
            Ok(())
        })
    }
}
