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
//! Streaming log redaction, UTF-8 reconstruction and bounded escape/framing regressions.

/// Shared checked fixture diagnostics for fallible setup and comparisons.
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
#[cfg(test)]
pub mod checks;

#[cfg(test)]
mod tests {
    //! Exercise the public helper API with deterministic fixtures.
    use dashboard_helper_protocol::Error;

    use super::checks::{Checked as _, check, check_eq};
    #[test]
    /// A newly registered nonce is redacted after prior text; intermediate escape syntax never reaches output.
    ///
    /// # Errors
    /// Return an error for fixture failure or a leaked registered nonce or escape sequence.
    fn late_delegation_secret_registration_and_escape_intermediates() -> Result<(), String> {
        let mut framer = StreamFramer::new(&[&"a".repeat(64)]).checked()?;
        let mut out = String::new();
        framer.push(b"prefix", |chunk, _| out.push_str(&chunk)).checked()?;
        let nonce = "b".repeat(64);
        framer.register_secret(&nonce).checked()?;
        framer
            .push(nonce.as_bytes(), |chunk, _| out.push_str(&chunk))
            .checked()?;
        framer.finish(|chunk, _| out.push_str(&chunk)).checked()?;
        check_eq!(out, "prefix[redacted]");
        check_eq!(frame(&[b"a\x1b(Bz"], &[])?.0, "az");
        Ok(())
    }
    use studio_helper::jobs::logs::StreamFramer;
    /// Returns concatenated framed `chunks` and per-record progress flags after redacting
    /// `secrets`; asserts each output/retention bound and reports invalid fixture input.
    ///
    /// # Errors
    /// Report stream rejection, retention or record-length overflow.
    fn frame(
        chunks: &[&[u8]],
        secrets: &[&str],
    ) -> Result<(String, Vec<bool>), String> {
        let mut framer = StreamFramer::new(secrets).checked()?;
        let mut texts = Vec::new();
        let mut progress = Vec::new();
        for bytes in chunks {
            framer
                .push(bytes, |chunk, is_progress| {
                    texts.push(chunk);
                    progress.push(is_progress);
                })
                .checked()?;
            check!(framer.retained_bytes() <= 326);
        }
        framer
            .finish(|chunk, is_progress| {
                texts.push(chunk);
                progress.push(is_progress);
            })
            .checked()?;
        check!(texts.iter().all(|chunk| chunk.len() <= 256), "each emitted chunk fits");
        Ok((texts.concat(), progress))
    }
    #[test]
    /// Every secret split and ANSI-interleaved reconstruction is redacted; duplicate/excess secret sets fail.
    ///
    /// # Errors
    /// Return an error for fixture failure or a missed split secret or invalid secret-set admission.
    fn fragmented_three_secrets_and_escape_reconstruction_never_reach_sinks() -> Result<(), String> {
        let first = "a".repeat(64);
        let second = format!("{}b", "a".repeat(63));
        let third = "c".repeat(64);
        for split in 0..=64 {
            let (left, right) = first.as_bytes().split_at_checked(split).checked()?;
            let (text, _) = frame(
                &[left, right, second.as_bytes(), third.as_bytes()],
                &[&first, &second, &third],
            )?;
            check_eq!(text, "[redacted][redacted][redacted]");
        }
        let (left, right) = first.split_at_checked(32).checked()?;
        let escaped = format!("{left}\x1b[31m{right}");
        let chunks: Vec<_> = escaped.as_bytes().chunks(1).collect();
        check_eq!(frame(&chunks, &[&first])?.0, "[redacted]");
        check!(StreamFramer::new(&[&first, &first]).is_err());
        check!(StreamFramer::new(&[&first, &second, &third, &"d".repeat(64)]).is_err());
        Ok(())
    }
    #[test]
    /// Split Unicode survives; malformed tails replace, CR progress stays distinct, long streams
    /// remain bounded and post-finish/oversize chunks are rejected.
    ///
    /// # Errors
    /// Return an error for fixture failure or lost UTF-8 data, excessive retention or incorrect closure.
    fn utf8_malformed_cr_and_endless_output_stay_bounded() -> Result<(), String> {
        let bytes = "\u{754c}\u{1f600}\u{e9}".as_bytes();
        for split in 0..=bytes.len() {
            let parts = bytes.split_at_checked(split).checked()?;
            check_eq!(frame(&<[&[u8]; 2]>::from(parts), &[])?.0, "\u{754c}\u{1f600}\u{e9}");
        }
        check_eq!(frame(&[b"a\xffb\xe2", b"\x82"], &[])?.0, "a\u{fffd}b\u{fffd}");
        let (text, progress) = frame(&[b"1\r", b"\n2\r3\n"], &[])?;
        check_eq!(text, "123");
        check_eq!(progress, [true, true, false]);
        let block = vec![b'x'; 4096];
        let chunks = vec![block.as_slice(); 1024];
        check_eq!(frame(&chunks, &[])?.0.len(), 4 * 1024 * 1024);
        check_eq!(frame(&[b"good\x1b]", block.as_slice()], &[])?.0, "good");
        let mut framer = StreamFramer::new(&[]).checked()?;
        check_eq!(framer.push(&vec![0; 4097], |_, _| {}), Err(Error::Bounds));
        framer.finish(|_, _| {}).checked()?;
        check_eq!(framer.push(b"late", |_, _| {}), Err(Error::Closed));
        Ok(())
    }
}
