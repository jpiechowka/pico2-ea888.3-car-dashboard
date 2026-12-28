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
//! Byte-identity, archive framing, filesystem alias and resource-admission regressions.
//! Fixtures are created exclusively under fresh process/counter-specific temporary directories.
extern crate alloc;
#[cfg(test)]
#[path = "../../dashboard-config/tests/support/fixtures.rs"]
mod fixtures;
#[path = "../../dashboard-config/tests/support/mod.rs"]
pub mod support;
#[cfg(test)]
mod tests {
    //! Preserve I/O failures separately from failed admission assertions.
    use alloc::collections::BTreeMap;
    use core::fmt::Write as _;
    use core::sync::atomic::{AtomicU64, Ordering};
    use std::env::temp_dir;
    use std::fs;
    use std::io::{self, Read, Write as _};
    use std::path::{Path, PathBuf};
    use std::process::id;

    use dashboard_provenance::{MANIFEST_LIMIT, read_manifest_bytes, verify_archive, verify_tree};
    use flate2::Compression;
    use flate2::read::GzDecoder;
    use flate2::write::GzEncoder;

    use super::support::{Checked as _, check, check_eq};

    /// Fail the read following a valid-looking JSON prefix.
    #[derive(Debug)]
    struct ReadFault;

    impl Read for ReadFault {
        /// Return a deterministic stream fault without modifying `buf`.
        ///
        /// The read after `{}` reports an error instead of EOF.
        /// See [`manifest_reader_requires_eof_and_stops_after_the_excess_byte`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-provenance/tests/verification.rs).
        ///
        /// # Errors
        ///
        /// Every read reports that the manifest stream was interrupted permanently.
        fn read(
            &mut self,
            buf: &mut [u8],
        ) -> io::Result<usize> {
            Err(io::Error::other(format!(
                "manifest read failed for {} bytes",
                buf.len()
            )))
        }
    }

    /// Return success when the byte budget includes its endpoint and excess input is left unread.
    ///
    /// # Errors
    ///
    /// Return a conversion error if this platform cannot represent the stream counter.
    ///
    /// Also fails if admission truncates input, overreads beyond the probe byte or accepts an I/O fault.
    #[test]
    fn manifest_reader_requires_eof_and_stops_after_the_excess_byte() -> Result<(), String> {
        let exact = vec![b' '; MANIFEST_LIMIT];
        check_eq!(read_manifest_bytes(exact.as_slice()), Ok(exact), "exact EOF");
        let mut excess = io::repeat(b'x').take(u64::try_from(MANIFEST_LIMIT).checked()?.checked_add(2).checked()?);
        check_eq!(
            read_manifest_bytes(&mut excess).as_deref(),
            Err(&String::from("manifest size limit")),
            "reject excess data"
        );
        check_eq!(excess.limit(), 1, "read one probe byte only");
        let partial = b"{}".as_slice().chain(ReadFault);
        let failure = read_manifest_bytes(partial);
        check!(
            failure.is_err_and(|message| message.starts_with("manifest read failed")),
            "a syntactically valid prefix cannot mask a read failure"
        );
        Ok(())
    }

    /// Process-local suffix for disjoint concurrently executing test fixture directories.
    static NEXT: AtomicU64 = AtomicU64::new(0);
    /// Owned temporary fixture; dropping removes only its freshly created directory tree.
    struct Fixture(
        /// Exclusive fixture root allocated by exclusive directory creation, never an existing directory.
        PathBuf,
    );
    impl Fixture {
        /// Return a fresh process/counter-named temporary directory.
        ///
        /// Each release-field mutation starts in a fresh directory.
        /// See [`pinned_release_and_overlay_inventory_cannot_be_changed_by_the_manifest`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-provenance/tests/verification.rs).
        ///
        /// # Errors
        /// Report collisions or failed creation without claiming ownership of an existing path.
        fn new() -> Result<Self, String> {
            let path = temp_dir().join(format!(
                "dashboard-provenance-{}-{}",
                id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::DirBuilder::new().create(&path).checked()?;
            Ok(Self(path))
        }

        /// Return success after writing exact `bytes` to fixture-relative `name`, creating parents.
        /// Use only fixture literals or reviewed paths.
        ///
        /// Overwriting `src/lib.rs` with CRLF preserves the extra carriage return.
        /// See [`exact_overlay_preserves_original_additions_and_rejects_changed_missing_extra_files`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-provenance/tests/verification.rs).
        ///
        /// # Errors
        /// Propagate missing parents and directory or file write failures.
        fn write(
            &self,
            name: &str,
            bytes: &[u8],
        ) -> Result<(), String> {
            let path = self.0.join(name);
            fs::create_dir_all(path.parent().checked()?).checked()?;
            fs::write(path, bytes).checked()
        }
    }
    impl Drop for Fixture {
        /// Remove the owned fixture tree; cleanup failures panic rather than silently leaking evidence.
        ///
        /// Each rejected manifest releases its temporary tree at the end of the iteration.
        /// See [`pinned_release_and_overlay_inventory_cannot_be_changed_by_the_manifest`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-provenance/tests/verification.rs).
        ///
        /// # Panics
        /// Cleanup failure leaves a diagnostic identifying the owned directory.
        fn drop(&mut self) {
            let removed = fs::remove_dir_all(&self.0);
            assert!(removed.is_ok(), "remove {}: {removed:?}", self.0.display());
        }
    }
    /// Return lowercase SHA256 for exact fixture `bytes`, without newline normalization.
    ///
    /// The bytes `abc` give a lowercase digest beginning `ba7816bf`.
    /// See [`sample_tree_and_archive_cover_the_same_bytes`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-provenance/tests/verification.rs).
    ///
    /// # Errors
    /// Return a formatting error if rendering a digest byte fails.
    fn digest(bytes: &[u8]) -> Result<String, String> {
        let mut result = String::new();
        for byte in sha2_const_stable::Sha256::new().update(bytes).finalize() {
            write!(result, "{byte:02x}").checked()?;
        }
        Ok(result)
    }
    /// Return JSON original/modified hash maps from trusted `original`/`modified` path-byte pairs.
    ///
    /// The overlay can both replace `src/lib.rs` and add `helper.rs`.
    /// See [`exact_overlay_preserves_original_additions_and_rejects_changed_missing_extra_files`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-provenance/tests/verification.rs).
    ///
    /// # Errors
    /// Reject duplicate fixture paths and propagate digest or JSON encoding failures.
    /// Duplicate-key rejection tests use raw JSON.
    fn maps(
        original: &[(&str, &[u8])],
        modified: &[(&str, &[u8])],
    ) -> Result<Vec<u8>, String> {
        let map = |pairs: &[(&str, &[u8])]| {
            let mut entries = BTreeMap::new();
            for &(path, bytes) in pairs {
                if entries.insert(path.to_owned(), digest(bytes)?).is_some() {
                    return Err(format!("duplicate fixture path: {path}"));
                }
            }
            Ok(entries)
        };
        serde_json::to_vec(&serde_json::json!({"original":map(original)?,"modified":map(modified)?})).checked()
    }
    #[test]
    /// Return success when the overlay matches and byte changes, omissions and extra files fail.
    ///
    /// # Errors
    /// Report fixture I/O or a mismatch in overlay precedence or byte identity.
    fn exact_overlay_preserves_original_additions_and_rejects_changed_missing_extra_files() -> Result<(), String> {
        let fixture = Fixture::new()?;
        fixture.write("src/lib.rs", b"patched\n")?;
        fixture.write("helper.rs", b"helper")?;
        let inventory = maps(
            &[("src/lib.rs", b"original\n")],
            &[("src/lib.rs", b"patched\n"), ("helper.rs", b"helper")],
        )?;
        verify_tree(&fixture.0, &inventory, false).checked()?;
        for bytes in [b"patched\r\n".as_slice(), b"changed"] {
            fixture.write("src/lib.rs", bytes)?;
            check!(verify_tree(&fixture.0, &inventory, false).is_err());
        }
        fixture.write("src/lib.rs", b"patched\n")?;
        fixture.write("extra", b"extra")?;
        check!(verify_tree(&fixture.0, &inventory, false).is_err());
        fs::remove_file(fixture.0.join("extra")).checked()?;
        fs::remove_file(fixture.0.join("helper.rs")).checked()?;
        check!(verify_tree(&fixture.0, &inventory, false).is_err());
        Ok(())
    }
    #[test]
    /// Return success only when a real top-level Cargo output directory can be ignored.
    ///
    /// # Errors
    /// Report an unexpected rejection or a nested target or regular file escaping validation.
    fn only_real_vendor_top_level_target_directory_is_ignored() -> Result<(), String> {
        let fixture = Fixture::new()?;
        fixture.write("src/lib.rs", b"source")?;
        fixture.write("target/build", b"generated")?;
        let inventory = maps(&[("src/lib.rs", b"source")], &[])?;
        verify_tree(&fixture.0, &inventory, true).checked()?;
        check!(verify_tree(&fixture.0, &inventory, false).is_err());
        fixture.write("src/target/extra", b"source")?;
        check!(verify_tree(&fixture.0, &inventory, true).is_err());
        fs::remove_dir_all(fixture.0.join("src/target")).checked()?;
        fs::remove_dir_all(fixture.0.join("target")).checked()?;
        fixture.write("target", b"not a directory")?;
        check!(verify_tree(&fixture.0, &inventory, true).is_err());
        Ok(())
    }
    #[test]
    /// Return success when path, hash, duplicate-key and empty-map violations are rejected.
    ///
    /// # Errors
    /// Report invalid fixture preparation or the unexpected acceptance of a bad manifest.
    fn manifest_rejects_noncanonical_paths_bad_hashes_duplicates_and_empty_original() -> Result<(), String> {
        let fixture = Fixture::new()?;
        fixture.write("a", b"x")?;
        for path in [
            "../a",
            "/a",
            "a\\b",
            "a/../b",
            "a//b",
            "a/./b",
            "C:/a",
            ".",
            "",
            "a/",
            "target/file",
        ] {
            check!(
                verify_tree(&fixture.0, &maps(&[(path, b"x")], &[])?, true).is_err(),
                "{path}"
            );
        }
        for hash in [String::new(), "0".repeat(63), "A".repeat(64), "g".repeat(64)] {
            let inventory = serde_json::to_vec(&serde_json::json!({"original":{"a":hash},"modified":{}})).checked()?;
            check!(verify_tree(&fixture.0, &inventory, true).is_err());
        }
        check!(verify_tree(&fixture.0, br#"{"original":{},"modified":{}}"#, true).is_err());
        let hash = digest(b"x")?;
        let duplicate = format!(r#"{{"original":{{"a":"{hash}","a":"{hash}"}},"modified":{{}}}}"#);
        check!(verify_tree(&fixture.0, duplicate.as_bytes(), false).is_err());
        Ok(())
    }
    #[test]
    /// Return success when matching hashes cannot admit a multiply linked file.
    ///
    /// # Errors
    /// Report failed hard-link creation or acceptance of the aliased files.
    fn hard_linked_source_is_rejected_even_when_its_bytes_match() -> Result<(), String> {
        let fixture = Fixture::new()?;
        fixture.write("a", b"x")?;
        fs::hard_link(fixture.0.join("a"), fixture.0.join("b")).checked()?;
        check!(verify_tree(&fixture.0, &maps(&[("a", b"x"), ("b", b"x")], &[])?, false).is_err());
        Ok(())
    }
    #[cfg(unix)]
    #[test]
    /// Return success when Unix symlinks fail at root, ancestor, source and ignored target boundaries.
    ///
    /// # Errors
    /// Report link creation, cleanup or verification failures.
    fn symlink_root_ancestor_source_and_ignored_target_are_rejected() -> Result<(), String> {
        use std::os::unix::fs::symlink;
        let outer = Fixture::new()?;
        outer.write("real/src/a", b"x")?;
        symlink(outer.0.join("real"), outer.0.join("link")).checked()?;
        let inventory = maps(&[("src/a", b"x")], &[])?;
        check!(verify_tree(&outer.0.join("link"), &inventory, true).is_err());
        check!(verify_tree(&outer.0.join("link/src"), &maps(&[("a", b"x")], &[])?, true).is_err());
        symlink(outer.0.join("real/src"), outer.0.join("real/target")).checked()?;
        check!(verify_tree(&outer.0.join("real"), &inventory, true).is_err());
        fs::remove_file(outer.0.join("real/target")).checked()?;
        fs::remove_file(outer.0.join("real/src/a")).checked()?;
        symlink("../../outside", outer.0.join("real/src/a")).checked()?;
        check!(verify_tree(&outer.0.join("real"), &inventory, false).is_err());
        Ok(())
    }
    /// Write and return a gzip/tar fixture at `path` with member `names` and exact payloads.
    /// `link` substitutes zero-length symlinks to outside for every member.
    ///
    /// A duplicate `demo-1/src/a` is encoded twice so admission can reject it.
    /// See [`archive_checks_original_not_overlay_and_rejects_duplicates_foreign_roots_links_and_bad_gzip`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-provenance/tests/verification.rs).
    ///
    /// # Errors
    /// Propagate size conversion, encoder, archive or filesystem failures.
    fn archive(
        path: &Path,
        names: &[(&str, &[u8])],
        link: bool,
    ) -> Result<Vec<u8>, String> {
        let encoder = GzEncoder::new(Vec::new(), Compression::default());
        let mut tar = tar::Builder::new(encoder);
        for &(name, bytes) in names {
            let mut header = tar::Header::new_gnu();
            header.set_size(u64::try_from(bytes.len()).checked()?);
            header.set_mode(0o644);
            if link {
                header.set_entry_type(tar::EntryType::Symlink);
                header.set_link_name("outside").checked()?;
                header.set_size(0);
            }
            header.set_cksum();
            tar.append_data(&mut header, name, if link { &[][..] } else { bytes })
                .checked()?;
        }
        let bytes = tar.into_inner().checked()?.finish().checked()?;
        fs::write(path, &bytes).checked()?;
        Ok(bytes)
    }
    #[test]
    /// Return success when only an intact archive of the original bytes under the expected root passes.
    ///
    /// # Errors
    /// Report preparation failures or acceptance of duplicates, foreign paths, symlinks or gzip damage.
    fn archive_checks_original_not_overlay_and_rejects_duplicates_foreign_roots_links_and_bad_gzip()
    -> Result<(), String> {
        let fixture = Fixture::new()?;
        let path = fixture.0.join("source.crate");
        let inventory = maps(&[("src/a", b"original")], &[("src/a", b"patched")])?;
        let initial = archive(&path, &[("demo-1/src/a", b"original")], false)?;
        verify_archive(&path, "demo-1", &digest(&initial)?, &inventory).checked()?;
        check!(verify_archive(&path, "demo-1", &"0".repeat(64), &inventory).is_err());
        for (members, link) in [
            (
                vec![("demo-1/src/a", b"original".as_slice()), ("demo-1/src/a", b"original")],
                false,
            ),
            (vec![("other-1/src/a", b"original".as_slice())], false),
            (vec![("demo-1/src/a", b"patched".as_slice())], false),
            (vec![("demo-1/src/a", b"".as_slice())], true),
        ] {
            let altered = archive(&path, &members, link)?;
            check!(verify_archive(&path, "demo-1", &digest(&altered)?, &inventory).is_err());
        }
        let bytes = archive(&path, &[("demo-1/src/a", b"original")], false)?;
        for trailing in [
            [bytes.as_slice(), b"extra"].concat(),
            [bytes.as_slice(), bytes.as_slice()].concat(),
        ] {
            fs::write(&path, &trailing).checked()?;
            check!(verify_archive(&path, "demo-1", &digest(&trailing)?, &inventory).is_err());
        }
        let truncated = bytes.get(..bytes.len().checked_sub(4).checked()?).checked()?;
        fs::write(&path, truncated).checked()?;
        check!(verify_archive(&path, "demo-1", &digest(truncated)?, &inventory).is_err());
        Ok(())
    }

    #[test]
    /// Current repository HAL/radio manifests must match their complete physical source trees.
    ///
    /// # Errors
    ///
    /// Return the verifier diagnostic on source drift, unavailable input or failed admission.
    ///
    /// Also fails if verification omits the archive disposition or HCI provenance.
    fn reviewed_repository_manifests_and_complete_trees_are_accepted() -> Result<(), String> {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../firmware/vendor");
        check!(dashboard_provenance::check_hal(&root, None)?.ends_with("archive=not supplied"));
        check!(dashboard_provenance::check_radio(&root)?.contains("bt-hci 0.10.1"));
        Ok(())
    }
    #[test]
    /// Return success only when the compiled HAL identity and required overlay paths are enforced.
    ///
    /// # Errors
    /// Report a missing fixture field or rejection at the wrong verification stage.
    fn pinned_release_and_overlay_inventory_cannot_be_changed_by_the_manifest() -> Result<(), String> {
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../firmware/vendor/embassy-rp-provenance.json");
        let baseline: serde_json::Value = serde_json::from_slice(&fs::read(source).checked()?).checked()?;
        for field in ["crate", "version", "archive_sha256", "url"] {
            let fixture = Fixture::new()?;
            let mut changed = baseline.clone();
            *changed.get_mut(field).checked()? = "other".into();
            fixture.write("embassy-rp-provenance.json", &serde_json::to_vec(&changed).checked()?)?;
            check!(
                dashboard_provenance::check_hal(&fixture.0, None)
                    .is_err_and(|error| error.contains("unexpected HAL source release"))
            );
        }
        let fixture = Fixture::new()?;
        let mut changed = baseline;
        check!(
            changed
                .get_mut("patched_files_sha256")
                .and_then(serde_json::Value::as_object_mut)
                .and_then(|entries| entries.remove("src/flash.rs"))
                .is_some(),
            "the negative control must remove the actual flash patch"
        );
        fixture.write("embassy-rp-provenance.json", &serde_json::to_vec(&changed).checked()?)?;
        check!(
            dashboard_provenance::check_hal(&fixture.0, None)
                .is_err_and(|error| error.contains("unexpected HAL patch inventory"))
        );
        Ok(())
    }

    #[test]
    /// Return success when oversized JSON and sparse files fail their respective admission limits.
    ///
    /// # Errors
    /// Report fixture I/O errors or an unexpected size diagnostic.
    fn resource_limits_fail_before_reading_unbounded_inputs() -> Result<(), String> {
        let fixture = Fixture::new()?;
        fixture.write("a", b"x")?;
        let huge = vec![b' '; MANIFEST_LIMIT + 1];
        check!(verify_tree(&fixture.0, &huge, false).is_err_and(|error| error.contains("manifest size limit")));
        let file = fs::File::create(fixture.0.join("a")).checked()?;
        file.set_len(dashboard_provenance::FILE_LIMIT + 1).checked()?;
        drop(file);
        check!(
            verify_tree(&fixture.0, &maps(&[("a", b"x")], &[])?, false)
                .is_err_and(|error| error.contains("size limit"))
        );
        Ok(())
    }
    #[cfg(windows)]
    #[test]
    /// Return success when Windows junctions fail before parent normalization or target skipping.
    ///
    /// # Errors
    /// Report junction setup or cleanup failures, acceptance of a link or altered source bytes.
    fn windows_junction_root_ancestor_and_ignored_target_are_rejected() -> Result<(), String> {
        use std::process::Command;
        let fixture = Fixture::new()?;
        fixture.write("real/src/a", b"x")?;
        let junction = |path: &Path, target: &Path| -> Result<(), String> {
            let status = Command::new("powershell.exe")
                .args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-Command",
                    "$ErrorActionPreference='Stop'; $null=New-Item -ItemType Junction -Path $env:PROVENANCE_LINK \
                     -Target $env:PROVENANCE_TARGET",
                ])
                .env("PROVENANCE_LINK", path)
                .env("PROVENANCE_TARGET", target)
                .status()
                .checked()?;
            check!(status.success());
            Ok(())
        };
        junction(&fixture.0.join("link"), &fixture.0.join("real"))?;
        let inventory = maps(&[("src/a", b"x")], &[])?;
        check!(verify_tree(&fixture.0.join("link"), &inventory, true).is_err_and(|error| error.contains("link")));
        check!(
            verify_tree(&fixture.0.join("link/src"), &maps(&[("a", b"x")], &[])?, true)
                .is_err_and(|error| error.contains("link"))
        );
        check!(verify_tree(&fixture.0.join("link/../real"), &inventory, true).is_err());
        fs::remove_dir(fixture.0.join("link")).checked()?;
        junction(&fixture.0.join("real/target"), &fixture.0.join("real/src"))?;
        check!(verify_tree(&fixture.0.join("real"), &inventory, true).is_err_and(|error| error.contains("link")));
        fs::remove_dir(fixture.0.join("real/target")).checked()?;
        check_eq!(fs::read(fixture.0.join("real/src/a")).checked()?, b"x");
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    /// Return success when a literal Unix backslash cannot impersonate a manifest path separator.
    ///
    /// # Errors
    /// Report filesystem errors or an unexpected path diagnostic.
    fn a_native_backslash_filename_cannot_impersonate_a_manifest_directory() -> Result<(), String> {
        let fixture = Fixture::new()?;
        fixture.write("a\\b", b"x")?;
        check!(
            verify_tree(&fixture.0, &maps(&[("a/b", b"x")], &[])?, false)
                .is_err_and(|error| error.contains("noncanonical"))
        );
        Ok(())
    }
    #[test]
    /// Return success when malformed tar paths, entry types, sizes and terminators are rejected.
    ///
    /// # Errors
    /// Report encoder errors, truncated fixture construction or admission of a corrupt archive.
    fn archive_paths_types_declared_sizes_and_end_blocks_are_validated_without_extraction() -> Result<(), String> {
        let fixture = Fixture::new()?;
        let path = fixture.0.join("a.crate");
        let inventory = maps(&[("a", b"x")], &[])?;
        for (name, kind, size) in [
            ("demo-1/../a", b'0', 1),
            ("demo-1/a", b'1', 0),
            ("demo-1/a", b'0', dashboard_provenance::FILE_LIMIT + 1),
            ("demo-1/a", b'x', 1),
        ] {
            let mut header = tar::Header::new_gnu();
            header.set_size(size);
            header.set_mode(0o644);
            header
                .as_mut_bytes()
                .get_mut(..name.len())
                .checked()?
                .copy_from_slice(name.as_bytes());
            header.set_entry_type(tar::EntryType::new(kind));
            header.set_cksum();
            let mut raw = header.as_bytes().to_vec();
            raw.extend([0; 1536]);
            let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
            encoder.write_all(&raw).checked()?;
            let compressed = encoder.finish().checked()?;
            fs::write(&path, &compressed).checked()?;
            check!(verify_archive(&path, "demo-1", &digest(&compressed)?, &inventory).is_err());
        }
        let bytes = archive(&path, &[("demo-1/a", b"x")], false)?;
        let mut stream = GzDecoder::new(bytes.as_slice());
        let mut raw = Vec::new();
        let decoded = stream.read_to_end(&mut raw).checked()?;
        check!(decoded >= 2048, "one header, one payload block and two zero blocks");
        for bad in [
            raw.get(..1024).checked()?.to_vec(),
            [raw.as_slice(), b"trailing"].concat(),
        ] {
            let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
            encoder.write_all(&bad).checked()?;
            let compressed = encoder.finish().checked()?;
            fs::write(&path, &compressed).checked()?;
            check!(verify_archive(&path, "demo-1", &digest(&compressed)?, &inventory).is_err());
        }
        Ok(())
    }

    #[test]
    /// Return success when zero file data cannot substitute for either post-member tar end block.
    ///
    /// # Errors
    /// Report failed encoding, an incomplete positive fixture or acceptance of a missing terminator.
    fn zero_file_data_cannot_substitute_for_tar_end_blocks() -> Result<(), String> {
        let fixture = Fixture::new()?;
        let path = fixture.0.join("zero.crate");
        let data = [0; 1024];
        let inventory = maps(&[("a", &data)], &[])?;
        let bytes = archive(&path, &[("demo-1/a", &data)], false)?;
        let mut raw = Vec::new();
        let decoded = GzDecoder::new(bytes.as_slice()).read_to_end(&mut raw).checked()?;
        check!(decoded >= 2560, "one header, two payload blocks and two zero blocks");
        for length in [1536, 2048] {
            let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
            encoder.write_all(raw.get(..length).checked()?).checked()?;
            let compressed = encoder.finish().checked()?;
            fs::write(&path, &compressed).checked()?;
            check!(
                verify_archive(&path, "demo-1", &digest(&compressed)?, &inventory).is_err(),
                "accepted only {} end bytes",
                length.checked_sub(1536).checked()?
            );
        }
        Ok(())
    }

    #[test]
    /// Return success when both the HCI release and its present source bytes are mandatory.
    ///
    /// # Errors
    /// Report missing source fixtures or acceptance of version or controller drift.
    fn hci_radio_identity_and_tree_are_mandatory() -> Result<(), String> {
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../firmware/vendor");
        let fixture = Fixture::new()?;
        for name in ["cyw43", "trouble-host", "bt-hci", "cyw43-firmware"] {
            let manifest_name = format!("{name}-provenance.json");
            let bytes = fs::read(source.join(&manifest_name)).checked()?;
            let manifest: serde_json::Value = serde_json::from_slice(&bytes).checked()?;
            fixture.write(&manifest_name, &bytes)?;
            let original = if name == "cyw43-firmware" { "files" } else { "original" };
            for map in [original, "modified"] {
                for path in manifest.get(map).checked()?.as_object().checked()?.keys() {
                    fixture.write(
                        &format!("{name}/{path}"),
                        &fs::read(source.join(name).join(path)).checked()?,
                    )?;
                }
            }
        }
        check!(dashboard_provenance::check_radio(&fixture.0).is_ok_and(|summary| summary.contains("bt-hci 0.10.1")));
        let path = fixture.0.join("bt-hci-provenance.json");
        let original = fs::read(&path).checked()?;
        let mut manifest: serde_json::Value = serde_json::from_slice(&original).checked()?;
        *manifest.get_mut("version").checked()? = "0.11.0".into();
        fs::write(&path, serde_json::to_vec(&manifest).checked()?).checked()?;
        check!(
            dashboard_provenance::check_radio(&fixture.0).is_err(),
            "unreviewed HCI release was ignored"
        );
        fs::write(&path, original).checked()?;
        fs::write(fixture.0.join("bt-hci/src/controller.rs"), b"changed controller").checked()?;
        check!(
            dashboard_provenance::check_radio(&fixture.0).is_err(),
            "changed HCI source was ignored"
        );
        Ok(())
    }

    /// Return success when the tree and archive examples share identical `abc` bytes and digest.
    ///
    /// # Errors
    /// Report a missing fixture, changed payload, digest discrepancy or rejected archive.
    #[test]
    fn sample_tree_and_archive_cover_the_same_bytes() -> Result<(), String> {
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
        let tree = fixtures.join("tree");
        let bytes = fs::read(tree.join("abc.txt")).checked()?;
        check_eq!(bytes.as_slice(), b"abc");
        check_eq!(
            digest(&bytes)?,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let manifest = maps(&[("abc.txt", &bytes)], &[])?;
        verify_tree(&tree, &manifest, false)?;
        let sample = fixtures.join("demo.tar.gz");
        verify_archive(
            &sample,
            "demo-1",
            "3ecf7badba593e5a5f465009a2a304e92c870a86e1a8016b0a52141e9faeae96",
            &manifest,
        )
    }
}
