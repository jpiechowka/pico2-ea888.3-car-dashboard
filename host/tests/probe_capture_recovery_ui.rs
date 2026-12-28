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
//! Journal/UI integration preserves readable supported evidence beside an unsupported sibling until explicit full
//! reset.

#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;

#[cfg(test)]
mod tests {
    //! Exercise immutable snapshot recovery and the separate simulated flash owner.

    use core::future::poll_fn;
    use core::task::Poll;

    use dashboard_core::discovery::capture_store::{ImageError, JournalImage, Storage as _};
    use dashboard_core::discovery::{capture_store as journal, capture_ui as ui};
    use embassy_futures::block_on;

    use super::checks::{Checked as _, check, check_eq};

    /// In-memory NOR model for the reserved four-slot range.
    struct Flash(
        /// Bytes addressed relative to `FLASH_OFFSET`, initialized erased by the test.
        Vec<u8>,
    );
    impl Flash {
        /// Returns the mutable fixture region of `length` bytes beginning at physical `offset`.
        ///
        /// The protected replacement case in
        /// [`older_valid_capture_remains_loadable_and_unknown_sibling_requires_full_reset_confirmation`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/host/tests/probe_capture_recovery_ui.rs)
        /// reads the same physical slot before and after reset.
        ///
        /// # Errors
        ///
        /// Rejects physical addresses outside the fixture before changing any bytes.
        fn region(
            &mut self,
            offset: u32,
            length: usize,
        ) -> Result<&mut [u8], &'static str> {
            let address = offset.checked_sub(journal::FLASH_OFFSET).ok_or("below reservation")?;
            let start = usize::try_from(address).map_err(|_overflow| "offset too large")?;
            self.0
                .get_mut(start..)
                .and_then(|tail| tail.get_mut(..length))
                .ok_or("outside reservation")
        }
    }
    impl journal::Storage for Flash {
        /// Report invalid test ranges and forbidden zero-to-one programming.
        type Error = &'static str;

        /// Reads the entire requested region at `offset` into `bytes`, returning unit.
        ///
        /// # Errors
        ///
        /// Returns an error before copying if the range leaves the reservation.
        fn read(
            &mut self,
            offset: u32,
            bytes: &mut [u8],
        ) -> impl Future<Output = Result<(), Self::Error>> {
            poll_fn(move |_| {
                bytes.copy_from_slice(self.region(offset, bytes.len())?);
                Poll::Ready(Ok(()))
            })
        }

        /// Erase one sector at `offset`, returning unit after all bytes become 0xFF.
        ///
        /// # Errors
        ///
        /// Rejects ranges beyond the physical image.
        fn erase_sector(
            &mut self,
            offset: u32,
        ) -> impl Future<Output = Result<(), Self::Error>> {
            poll_fn(move |_| {
                self.region(offset, journal::SECTOR_BYTES)?.fill(255);
                Poll::Ready(Ok(()))
            })
        }

        /// AND-programs `bytes` at `offset` and returns unit after all writes.
        ///
        /// # Errors
        ///
        /// An invalid range rejects the operation. A zero-to-one transition rejects the
        /// offending byte without undoing earlier simulated programming.
        fn program_page(
            &mut self,
            offset: u32,
            bytes: &[u8; journal::PAGE_BYTES],
        ) -> impl Future<Output = Result<(), Self::Error>> {
            poll_fn(move |_| {
                for (target, source) in self.region(offset, bytes.len())?.iter_mut().zip(bytes) {
                    if *target & source != *source {
                        return Poll::Ready(Err("attempted zero-to-one programming"));
                    }
                    *target &= source;
                }
                Poll::Ready(Ok(()))
            })
        }
    }

    /// Unknown sibling schema blocks overwrite but permits loading the older supported copy; only confirmed Reset
    /// erases both.
    ///
    /// # Errors
    ///
    /// Return any disagreement between the live journal, backup and UI recovery policy.
    #[test]
    fn older_valid_capture_remains_loadable_and_unknown_sibling_requires_full_reset_confirmation() -> Result<(), String>
    {
        block_on(async {
            let mut flash = Flash(vec![255; journal::JOURNAL_BYTES]);
            check_eq!(
                journal::save_slot(&mut flash, 0, b"older supported capture")
                    .await
                    .checked()?
                    .generation,
                1
            );
            check_eq!(
                journal::save_slot(&mut flash, 0, b"newer unsupported capture")
                    .await
                    .checked()?
                    .generation,
                2
            );
            flash
                .0
                .get_mut(journal::COPY_BYTES..)
                .checked()?
                .get_mut(8..10)
                .checked()?
                .copy_from_slice(&2_u16.to_le_bytes());
            let info = journal::inspect_slot(&mut flash, 0).await.checked()?;
            check_eq!(info.selected().checked()?.generation, 1);
            check_eq!(
                info.copies().get(1),
                Some(&Err(journal::CopyIssue::UnsupportedSchema(2)))
            );
            let status = ui::slot_from_journal(&info);
            check_eq!(status, ui::Slot::SavedBlocked { generation: 1 });
            check_eq!(
                journal::save_slot(&mut flash, 0, b"replacement").await,
                Err(journal::Error::UnsupportedSchema(2))
            );
            let mut state = ui::CaptureUi::new();
            let context = ui::Context {
                save: ui::SaveAvailability::Ready,
                revision: 1,
            };
            check_eq!(state.input(ui::Input::XDown, 0, context), None);
            let ui::Action::Refresh { id } = state.tick(2000).checked()? else {
                return Err(String::from("unexpected capture action"));
            };
            check!(state.complete(
                id,
                ui::Completion::listed([status, ui::Slot::Empty, ui::Slot::Empty, ui::Slot::Empty], [None; 4]),
            ));
            check_eq!(state.input(ui::Input::XUp, 2001, context), None);
            let ui::Action::Load { id: load_id, slot: 0 } = state.input(ui::Input::Click, 2100, context).checked()?
            else {
                return Err(String::from("unexpected capture action"));
            };
            let mut output = [0; 128];
            let loaded = journal::load_slot(&mut flash, 0, &mut output).await.checked()?;
            check_eq!(
                output.get(..usize::try_from(loaded.length).checked()?).checked()?,
                b"older supported capture"
            );
            let mut backup = JournalImage::new(&flash.0).checked()?;
            check_eq!(journal::inspect_slot(&mut backup, 0).await.checked()?, info);
            let mut recovered = [0; 128];
            check_eq!(journal::load_slot(&mut backup, 0, &mut recovered).await, Ok(loaded));
            check_eq!(recovered, output);
            check_eq!(
                journal::save_slot(&mut backup, 0, b"replacement").await,
                Err(journal::Error::UnsupportedSchema(2))
            );
            check!(state.complete(load_id, ui::Completion::loaded(1)));
            check_eq!(state.input(ui::Input::Back, 2200, context), None);
            check_eq!(state.input(ui::Input::XDown, 2300, context), None);
            check_eq!(state.input(ui::Input::XUp, 2301, context), None);
            check_eq!(state.screen(), ui::Screen::ConfirmReset);
            check_eq!(state.input(ui::Input::Back, 2302, context), None);
            check_eq!(journal::inspect_slot(&mut flash, 0).await.checked()?, info);
            check_eq!(state.input(ui::Input::XDown, 2400, context), None);
            check_eq!(state.input(ui::Input::XUp, 2401, context), None);
            let ui::Action::Reset { id: reset_id, slot: 0 } = state.input(ui::Input::Click, 2402, context).checked()?
            else {
                return Err(String::from("unexpected capture action"));
            };
            journal::reset_slot(&mut flash, 0).await.checked()?;
            check!(state.complete(reset_id, ui::Completion::reset()));
            check_eq!(state.slots().first(), Some(&ui::Slot::Empty));
            check!(
                journal::inspect_slot(&mut flash, 0)
                    .await
                    .checked()?
                    .copies()
                    .iter()
                    .all(|copy| *copy == Err(journal::CopyIssue::Empty))
            );
            Ok(())
        })
    }

    /// Borrow a complete backup without copying it. Keep reads within a single page.
    ///
    /// # Errors
    ///
    /// Return an accepted bad size, leaked bytes, invalid read or modified error output.
    #[test]
    fn image_bounds_and_redaction() -> Result<(), String> {
        let mut bytes = vec![0_u8; journal::JOURNAL_BYTES.strict_add(1)];
        check_eq!(journal::JOURNAL_BYTES, 98_304);
        check_eq!(size_of::<JournalImage<'_>>(), size_of::<&u8>());
        for length in [0, 1, 8192, 98_303, 98_305] {
            let invalid = JournalImage::new(bytes.get(..length).checked()?);
            check!(matches!(invalid,Err(ImageError::InvalidLength{actual}) if actual==length));
        }
        let raw = bytes.get_mut(..journal::JOURNAL_BYTES).checked()?;
        raw.get_mut(253..256).checked()?.copy_from_slice(&[11, 22, 33]);
        *raw.last_mut().checked()? = 99;
        let mut image = JournalImage::new(raw).checked()?;
        let summary = format!("{image:?}");
        check_eq!(summary, "JournalImage { length: 98304, .. }");
        let base = journal::FLASH_OFFSET;
        let end = base
            .checked_add(u32::try_from(journal::JOURNAL_BYTES).checked()?)
            .checked()?;
        let last = end.checked_sub(1).checked()?;
        block_on(async {
            let mut unaligned = [0; 3];
            image.read(base.strict_add(253), &mut unaligned).await.checked()?;
            check_eq!(unaligned, [11, 22, 33]);
            let mut byte = [0];
            image.read(last, &mut byte).await.checked()?;
            check_eq!(byte, [99]);
            image.read(last, &mut []).await.checked()?;
            let mut page = [0; journal::PAGE_BYTES];
            image.read(base, &mut page).await.checked()?;
            check_eq!(page.as_slice(), raw.get(..journal::PAGE_BYTES).checked()?);
            for offset in [0, base.strict_sub(1), end, u32::MAX] {
                check_eq!(image.read(offset, &mut byte).await, Err(ImageError::OutsideReservation));
                check_eq!(byte, [99]);
                check_eq!(image.read(offset, &mut []).await, Err(ImageError::OutsideReservation));
            }
            let mut over = [42; journal::PAGE_BYTES.strict_add(1)];
            check_eq!(image.read(base, &mut over).await, Err(ImageError::PageBoundary));
            check_eq!(over, [42; journal::PAGE_BYTES.strict_add(1)]);
            for offset in [base.strict_add(254), last] {
                check_eq!(image.read(offset, &mut unaligned).await, Err(ImageError::PageBoundary));
                check_eq!(unaligned, [11, 22, 33]);
            }
            Ok(())
        })
    }

    /// Inspect blank slots and two generations, then exercise both refused mutation routes.
    ///
    /// # Errors
    ///
    /// Return any changed byte, missing generation, unexpected writer success or readback mismatch.
    #[test]
    fn journal_image_matches_ram_and_never_mutates() -> Result<(), String> {
        block_on(async {
            let mut flash = Flash(vec![255; journal::JOURNAL_BYTES]);
            let mut blank = JournalImage::new(&flash.0).checked()?;
            for slot in 0..journal::SLOT_COUNT {
                let state = journal::inspect_slot(&mut blank, slot).await.checked()?;
                check_eq!(state.copies(), &[Err(journal::CopyIssue::Empty); 2]);
                check_eq!(state.selected(), None);
            }
            let older = journal::save_slot(&mut flash, 3, b"older").await.checked()?;
            let payload = [0xA5; journal::PAYLOAD_MAX];
            let newest = journal::save_slot(&mut flash, 3, &payload).await.checked()?;
            check_eq!(newest.generation, 2);
            let expected = journal::inspect_slot(&mut flash, 3).await.checked()?;
            let before = journal::crc32(&flash.0);
            let mut backup = JournalImage::new(&flash.0).checked()?;
            check_eq!(journal::inspect_slot(&mut backup, 3).await, Ok(expected));
            let mut output = [0; journal::PAYLOAD_MAX];
            check_eq!(journal::load_slot(&mut backup, 3, &mut output).await, Ok(newest));
            check_eq!(output, payload);
            let mut previous = [42; 6];
            check_eq!(journal::load_copy(&mut backup, older, &mut previous).await, Ok(older));
            check_eq!(&previous, b"older*");
            let mut prefix = [0; journal::PAGE_BYTES];
            journal::read_prefix(&mut backup, newest, &mut prefix).await.checked()?;
            check_eq!(prefix, [0xA5; journal::PAGE_BYTES]);
            journal::read_prefix(&mut backup, newest, &mut []).await.checked()?;
            for offset in [0, journal::FLASH_OFFSET, u32::MAX] {
                check_eq!(
                    backup.erase_sector(offset).await,
                    Err(ImageError::ReadOnly {
                        offset,
                        bytes: journal::SECTOR_BYTES
                    })
                );
                check_eq!(
                    backup.program_page(offset, &prefix).await,
                    Err(ImageError::ReadOnly {
                        offset,
                        bytes: journal::PAGE_BYTES
                    })
                );
            }
            let slot_start =
                journal::FLASH_OFFSET.strict_add(3_u32.strict_mul(u32::try_from(journal::SLOT_BYTES).checked()?));
            let refused = ImageError::ReadOnly {
                offset: slot_start,
                bytes: journal::SECTOR_BYTES,
            };
            check_eq!(
                journal::save_slot(&mut backup, 3, b"attempt").await,
                Err(journal::Error::Storage(refused))
            );
            check_eq!(
                journal::reset_slot(&mut backup, 3).await,
                Err(journal::Error::Storage(refused))
            );
            check_eq!(journal::inspect_slot(&mut backup, 3).await, Ok(expected));
            check_eq!(journal::crc32(&flash.0), before);
            Ok(())
        })
    }
}
