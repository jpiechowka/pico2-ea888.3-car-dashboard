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
//! Owned EAV decoding across frozen schemas and the current device format.

#[cfg(test)]
mod tests {
    //! Keep host stack and schema-boundary probes independent of the production worker.
    use core::iter::once;
    use std::io;
    use std::panic::resume_unwind;
    use std::thread::Builder;

    use dashboard_config::{ConfigError, Field, HEADER_BYTES, VERSION, ValidatedConfig, crc32, decode};

    /// One real default document from each release prior to the ignition widget.
    const LEGACY: [&[u8]; 6] = [
        include_bytes!("fixtures/v1-default.eav"),
        include_bytes!("fixtures/v2-default.eav"),
        include_bytes!("fixtures/v3-default.eav"),
        include_bytes!("fixtures/v4-default.eav"),
        include_bytes!("fixtures/v5-default.eav"),
        include_bytes!("fixtures/v6-default.eav"),
    ];

    /// Current EAV produced from the shipped dashboard JSON.
    const CURRENT: &[u8] = include_bytes!("../../../configs/default.eav");

    /// The previous x64 debug frame alone exceeded this 512 KiB test stack.
    /// The production host worker retains its independently chosen 2 MiB limit.
    const TEST_STACK_BYTES: usize = 512 * 1024;

    /// Check the version and widget count after admitting one complete EAV file.
    ///
    /// # Panics
    ///
    /// Panics if `bytes` fail admission or lose the expected number of `widgets`.
    fn check_widgets(
        bytes: &[u8],
        widgets: usize,
    ) {
        let summary = decode(bytes).map(|admitted| (admitted.config().version, admitted.config().widgets.len()));
        assert_eq!(
            summary,
            Ok((VERSION, widgets)),
            "owned decode lost widgets or failed to migrate"
        );
    }

    /// Check the current default, every legacy schema and the full 64-widget v6 fixture.
    ///
    /// # Panics
    ///
    /// Panics if a supported input fails or a device build migrates legacy bytes.
    fn exercise_schemas() {
        check_widgets(CURRENT, 8);
        for bytes in LEGACY {
            if cfg!(feature = "json") {
                check_widgets(bytes, 8);
            } else {
                assert_eq!(
                    decode(bytes),
                    Err(ConfigError::Version),
                    "device accepted a historical schema"
                );
            }
        }
        #[cfg(feature = "json")]
        check_widgets(include_bytes!("fixtures/v6-capacity-1x1.eav"), 64);
    }

    /// Exercise one schema at a time on a bounded worker, returning success after all checks.
    ///
    /// # Errors
    ///
    /// Returns the operating system error if the worker cannot start.
    ///
    /// # Panics
    ///
    /// Propagates a worker assertion failure on incorrect admission.
    #[test]
    fn owned_decode_fits_one_schema_stack() -> io::Result<()> {
        let worker = Builder::new().stack_size(TEST_STACK_BYTES).spawn(exercise_schemas)?;
        if let Err(failure) = worker.join() {
            resume_unwind(failure);
        }
        Ok(())
    }

    /// Input changes made before regenerating the envelope length and CRC.
    enum Mutation {
        /// Keep a canonical wire shape but refer to the nonexistent boot view zero.
        MissingView,
        /// Append data after a complete model whose boot view is also invalid.
        TrailingByte,
        /// Encode the small inner schema number as an overlong two-byte varint.
        OverlongVersion,
    }

    /// Apply `mutation` to one frozen EAV default in `bytes` and return the actual admission result.
    ///
    /// # Errors
    ///
    /// Reports a malformed fixture length or the production decoder's rejection of the resealed file.
    fn decode_modified(
        bytes: &[u8],
        mutation: &Mutation,
    ) -> Result<ValidatedConfig, ConfigError> {
        let (_, payload) = bytes.split_first_chunk::<HEADER_BYTES>().ok_or(ConfigError::Length)?;
        let (&[schema, catalogue, boot], tail) = payload.split_first_chunk::<3>().ok_or(ConfigError::Length)?;
        let mut body = match *mutation {
            Mutation::OverlongVersion => [schema | 0x80, 0, catalogue, boot].to_vec(),
            Mutation::MissingView | Mutation::TrailingByte => [schema, catalogue, 0].to_vec(),
        };
        body.extend_from_slice(tail);
        if matches!(*mutation, Mutation::TrailingByte) {
            body.push(0);
        }
        let mut envelope = b"EAV1".to_vec();
        envelope.extend_from_slice(&u16::from(schema).to_le_bytes());
        let length = u16::try_from(body.len()).map_err(|_overflow| ConfigError::Length)?;
        envelope.extend_from_slice(&length.to_le_bytes());
        let mut checked = envelope.clone();
        checked.extend_from_slice(&body);
        envelope.extend_from_slice(&crc32(&checked).to_le_bytes());
        envelope.extend_from_slice(&body);
        decode(&envelope)
    }

    /// Redundant version bytes and trailing bytes must fail before semantic checks.
    ///
    /// # Panics
    ///
    /// Panics if a resealed malformed input bypasses canonical or semantic admission.
    #[test]
    fn canonical_bytes_precede_semantic_admission() {
        let inputs = LEGACY
            .into_iter()
            .filter(|_| cfg!(feature = "json"))
            .chain(once(CURRENT));
        for bytes in inputs {
            assert!(
                matches!(
                    decode_modified(bytes, &Mutation::MissingView),
                    Err(ConfigError::Validation(error)) if error.field == Field::BootView
                ),
                "canonical payload must reach boot view validation"
            );
            assert_eq!(
                decode_modified(bytes, &Mutation::TrailingByte),
                Err(ConfigError::Payload),
                "trailing data must fail before boot view validation"
            );
            assert_eq!(
                decode_modified(bytes, &Mutation::OverlongVersion),
                Err(ConfigError::Payload),
                "an overlong schema must fail canonical admission"
            );
        }
    }
}
